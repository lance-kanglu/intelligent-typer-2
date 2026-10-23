#!/usr/bin/env python3
"""生成 THIRD_PARTY_LICENSES.md：随二进制分发的第三方许可清单。

用法 (项目根目录)：

    python utils/gen_licenses.py

数据来源只有两处，都在本机：`cargo metadata --locked` 给出的实际依赖图
(仅 x86_64-pc-windows-msvc 目标下的 normal + build 依赖，不含 dev 依赖)，
以及 cargo 缓存里每个 crate 自带的 LICENSE / COPYING / NOTICE 文件。

输出的表格里「声明许可」是 crate 自己写的 SPDX 表达式，「采用许可」是本项目
按 `OR` 条款选定的那一项 (优先 Apache-2.0，其次 MIT，再往后见 RANK)。
依赖变了就重新跑一次本脚本，不需要手改生成物。
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys

TARGET = "x86_64-pc-windows-msvc"
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUTPUT = os.path.join(ROOT, "THIRD_PARTY_LICENSES.md")

# 双许可时优先选的条款：Apache-2.0 排第一，MIT 次之。
RANK = [
    "Apache-2.0",
    "MIT",
    "Unicode-3.0",
    "BSD-3-Clause",
    "BSD-2-Clause",
    "ISC",
    "Zlib",
    "CC0-1.0",
    "0BSD",
    "MPL-2.0",
    "CDLA-Permissive-2.0",
]


def rank(license_id: str) -> int:
    try:
        return RANK.index(license_id)
    except ValueError:
        return len(RANK)


def chosen_licenses(expression: str) -> list[str]:
    """按 OR 条款挑一项、按 AND 条款全留。"""
    if not expression:
        return []
    # 旧式写法 `MIT/Apache-2.0` 与括号都归一化成 OR / 空格。
    text = expression.replace("/", " OR ").replace("(", " ").replace(")", " ")
    text = re.sub(r"\s+", " ", text).strip()
    picked: list[str] = []
    for part in re.split(r"\s+AND\s+", text):
        options = [option.strip() for option in re.split(r"\s+OR\s+", part) if option.strip()]
        if not options:
            continue
        # `Apache-2.0 WITH LLVM-exception` 在没有别的备选时只保留主体条款。
        options = [option.split(" WITH ")[0].strip() for option in options]
        best = min(options, key=rank)
        if best not in picked:
            picked.append(best)
    return picked


def read_text(path: str) -> str:
    with open(path, encoding="utf-8", errors="replace") as handle:
        return handle.read()


def license_files(manifest_path: str) -> list[tuple[str, str]]:
    directory = os.path.dirname(manifest_path)
    try:
        names = sorted(os.listdir(directory))
    except OSError:
        return []
    found = []
    for name in names:
        if re.match(r"^(LICEN[SC]E|COPYING|NOTICE)", name, re.I):
            found.append((name, read_text(os.path.join(directory, name))))
    return found


def classify(text: str) -> str | None:
    lowered = text.lower()
    if "apache license" in lowered and "version 2.0" in lowered:
        return "Apache-2.0"
    if "mozilla public license version 2.0" in lowered:
        return "MPL-2.0"
    if "unicode license v3" in lowered:
        return "Unicode-3.0"
    if "cc0 1.0 universal" in lowered or "creative commons cc0 1.0" in lowered:
        return "CC0-1.0"
    if "community data license agreement" in lowered:
        return "CDLA-Permissive-2.0"
    if "bsd zero clause" in lowered:
        return "0BSD"
    if "boost software license" in lowered:
        return "BSL-1.0"
    if "permission is hereby granted, free of charge" in lowered:
        return "MIT"
    if "redistribution and use in source and binary forms" in lowered:
        return "BSD-3-Clause" if "neither the name" in lowered else "BSD-2-Clause"
    if "permission to use, copy, modify, and/or distribute this software" in lowered:
        return "ISC"
    if "provided 'as-is'" in lowered or 'provided "as-is"' in lowered:
        return "Zlib"
    if "this is free and unencumbered software" in lowered:
        return "Unlicense"
    return None


def canonical_texts(packages: list[dict], families: set[str]) -> dict[str, str]:
    """每种许可挑一份正文完整、不掺杂别的条款的全文。"""
    texts: dict[str, str] = {}
    for family in families:
        text = canonical_text(packages, family)
        if text:
            texts[family] = text
    return texts


# 首选来源：这些 crate 的许可文件就是标准全文，取它们最稳。
CANONICAL_SOURCE = {
    "MIT": ("aho-corasick", "LICENSE-MIT"),
    "Apache-2.0": ("anyhow", "LICENSE-APACHE"),
    "Unicode-3.0": ("icu_collections", "LICENSE"),
    "CC0-1.0": ("notify", "LICENSE-CC0"),
    "MPL-2.0": ("option-ext", "LICENSE.txt"),
    "CDLA-Permissive-2.0": ("webpki-roots", "LICENSE"),
    "BSD-3-Clause": ("tiny-skia", "LICENSE"),
    "BSD-2-Clause": ("arrayref", "LICENSE"),
    "ISC": ("untrusted", "LICENSE.txt"),
    "Zlib": ("foldhash", "LICENSE"),
    "0BSD": ("enum-iterator", "LICENSE"),
}


def canonical_text(packages: list[dict], family: str) -> str | None:
    preferred = CANONICAL_SOURCE.get(family)
    if preferred:
        for package in packages:
            if package["name"] != preferred[0]:
                continue
            for name, text in license_files(package["manifest_path"]):
                if name.lower() == preferred[1].lower():
                    return normalize(text, family)
    for package in packages:
        for _, text in license_files(package["manifest_path"]):
            if classify(text) != family:
                continue
            # 有的 crate 把多个许可与图标清单塞进一个 LICENSE，不能当全文用。
            if family == "Apache-2.0" and len(text) < 5000:
                continue
            if family == "MIT" and not re.search(r"MIT License", text, re.I):
                continue
            if family in ("BSD-3-Clause", "BSD-2-Clause") and len(text) > 5000:
                continue
            if len(text) > 20000:
                continue
            return normalize(text, family)
    return None


def normalize(text: str, family: str) -> str:
    """统一换行、去掉整篇的 `//` 注释前缀，把版权行换成对版权声明一节的引用。"""
    text = text.replace("\r\n", "\n").replace("\r", "\n").strip("\n")
    lines = text.splitlines()
    body = [line for line in lines if line.strip()][:30]
    comments = sum(1 for line in body if line.lstrip().startswith("//"))
    if comments >= len(body) / 2:
        lines = [re.sub(r"^\s*//\s?", "", line) for line in lines]
    if family in {"MIT", "BSD-3-Clause", "BSD-2-Clause", "ISC", "Zlib", "0BSD"}:
        out: list[str] = []
        placed = False
        for line in lines:
            stripped = re.sub(r"^[\s/#*;!-]+", "", line).strip()
            if COPYRIGHT.match(stripped) and re.search(r"\d{4}", stripped):
                if not placed:
                    out.append("Copyright (c) 各依赖的作者，见上文「版权声明」一节。")
                    placed = True
                continue
            out.append(line)
        lines = out
    while lines and not lines[0].strip():
        lines.pop(0)
    return "\n".join(lines).rstrip()


COPYRIGHT = re.compile(r"^(?:copyright|©|\(c\))\b", re.I)


def copyright_lines(files: list[tuple[str, str]]) -> list[str]:
    lines: list[str] = []
    for _, text in files:
        for line in text.splitlines():
            stripped = re.sub(r"^[\s/#*;!-]+", "", line).strip()
            # 只收真正的版权声明行 (带年份)，跳过 CC0 里
            # 「Copyright and Related Rights」这类定义。
            if not COPYRIGHT.match(stripped) or not re.search(r"\d{4}", stripped):
                continue
            if len(stripped) > 200:
                continue
            if stripped not in lines:
                lines.append(stripped)
    return lines


def source_url(package: dict) -> str:
    repository = package.get("repository")
    if repository:
        return repository
    source = package.get("source") or ""
    if source.startswith("git+"):
        return source.removeprefix("git+").split("#", 1)[0]
    return f"https://crates.io/crates/{package['name']}"


def built_packages(metadata: dict) -> list[dict]:
    """`cargo tree` 里实际参与构建的 crate，按名字与版本对回 metadata 的条目。

    只用 metadata 的 resolve 图会多出只在别的平台 / 别的 feature 组合下才用到的
    crate；`cargo tree --target ... --edges normal,build` 才对应真正编进 exe 的集合。
    """
    raw = subprocess.run(
        [
            "cargo",
            "tree",
            "--locked",
            "--target",
            TARGET,
            "--edges",
            "normal,build",
            "--prefix",
            "none",
            "--no-dedupe",
        ],
        cwd=ROOT,
        check=True,
        capture_output=True,
    ).stdout.decode("utf-8")
    root_id = metadata["resolve"]["root"]
    wanted: set[tuple[str, str]] = set()
    for line in raw.splitlines():
        # 形如 `name v1.2.3`、`name v1.2.3 (proc-macro)`、`name v1.2.3 (source)`。
        match = re.match(r"^(\S+) v(\S+?)(?:\s|$)", line)
        if match:
            wanted.add((match.group(1), match.group(2)))
    packages = []
    for package in metadata["packages"]:
        if package["id"] == root_id:
            continue
        if (package["name"], package["version"]) in wanted:
            packages.append(package)
    packages.sort(key=lambda package: (package["name"], package["version"]))
    return packages


def notice_files(packages: list[dict]) -> list[tuple[dict, str]]:
    """上游附带的 NOTICE 文件：Apache-2.0 §4(d) 要求随分发一起保留。"""
    found: list[tuple[dict, str]] = []
    for package in packages:
        for name, text in license_files(package["manifest_path"]):
            if name.upper().startswith("NOTICE") and text.strip():
                found.append((package, text.strip()))
    return found


def fenced(text: str) -> str:
    text = text.strip("\n").rstrip()
    return "````text\n" + text + "\n````"


def main() -> int:
    try:
        raw = subprocess.run(
            [
                "cargo",
                "metadata",
                "--format-version",
                "1",
                "--locked",
                "--filter-platform",
                TARGET,
            ],
            cwd=ROOT,
            check=True,
            capture_output=True,
        ).stdout
    except (OSError, subprocess.CalledProcessError) as error:
        print(f"读取 cargo metadata 失败：{error}", file=sys.stderr)
        return 1
    metadata = json.loads(raw.decode("utf-8"))
    packages = built_packages(metadata)

    adopted: dict[str, list[str]] = {}
    for package in packages:
        licenses = chosen_licenses(package.get("license") or "")
        package["_adopted"] = licenses
        for license_id in licenses:
            adopted.setdefault(license_id, []).append(package["name"])
    texts = canonical_texts(packages, set(adopted))

    out: list[str] = []
    out.append("# 第三方依赖许可")
    out.append("")
    out.append(
        "> 本文件由 `utils/gen_licenses.py` 生成，覆盖 `Cargo.lock` 锁定的版本、"
        f"`{TARGET}` 目标下实际参与构建 (normal + build) 的第三方 crate。"
        "依赖变动后重新运行脚本即可，不要手改。"
    )
    out.append("")
    out.append(
        "本项目自身以 MIT 许可发布，条款见 [LICENSE](LICENSE)；"
        "手写的第三方来源说明与 rust-cn-seg / jieba 的许可见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。"
    )
    out.append("")
    out.append(f"共 {len(packages)} 个 crate。")
    out.append("")

    out.append("## 依赖清单")
    out.append("")
    out.append(
        "「声明许可」是 crate 自己声明的 SPDX 表达式；「采用许可」是本项目按 `OR` 条款选定的一项"
        " (双许可时优先 Apache-2.0，其次 MIT)，下面的许可全文按这一列给出。"
    )
    out.append("")
    out.append("| crate | 版本 | 声明许可 | 采用许可 |")
    out.append("| --- | :-: | --- | --- |")
    for package in packages:
        declared = (package.get("license") or "未声明").replace("|", "\\|")
        picked = " AND ".join(package["_adopted"]) or "未声明"
        out.append(
            f"| `{package['name']}` | {package['version']} | {declared} | {picked} |"
        )
    out.append("")

    out.append("## 版权声明")
    out.append("")
    out.append(
        "按 crate 列出其许可文件里的版权行。上游没附许可文件的 crate 只能标注来源，"
        "版权归其贡献者所有。"
    )
    out.append("")
    missing: list[dict] = []
    for package in packages:
        files = license_files(package["manifest_path"])
        lines = copyright_lines(files)
        if lines:
            out.append(f"- `{package['name']} {package['version']}`：{'；'.join(lines)}")
        else:
            missing.append(package)
    out.append("")
    if missing:
        out.append("以下 crate 的发布包没有附带许可文件，无法自动提取版权行，按声明的条款使用：")
        out.append("")
        for package in missing:
            declared = package.get("license") or "未声明"
            out.append(
                f"- `{package['name']} {package['version']}` ({declared})：{source_url(package)}"
            )
        out.append("")

    out.append("## 许可全文")
    out.append("")

    # 每种许可放一份全文；MIT / BSD / ISC / Zlib / 0BSD 的版权行已换成对上一节的引用，
    # 具体作者与年份见「版权声明」。
    for license_id in sorted(adopted, key=lambda value: (rank(value), value)):
        names = sorted(set(adopted[license_id]))
        out.append(f"### {license_id}")
        out.append("")
        out.append(f"适用 {len(names)} 个 crate：{'、'.join(names)}。")
        out.append("")
        text = texts.get(license_id)
        if text:
            out.append(fenced(text))
        else:
            out.append("(上游发布包未附该许可的全文，以 SPDX 官方文本为准。)")
        out.append("")

    notices = notice_files(packages)
    if notices:
        out.append("## NOTICE")
        out.append("")
        out.append("上游随源码包附带的 NOTICE 文件，原样收录 (Apache-2.0 §4(d))：")
        out.append("")
        for package, text in notices:
            out.append(f"### {package['name']} {package['version']}")
            out.append("")
            out.append(fenced(text))
            out.append("")

    with open(OUTPUT, "w", encoding="utf-8", newline="\n") as handle:
        handle.write("\n".join(out).rstrip() + "\n")
    print(f"已生成 {os.path.relpath(OUTPUT, ROOT)}：{len(packages)} 个 crate")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
