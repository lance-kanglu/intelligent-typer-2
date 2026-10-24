# 第三方声明

本项目 (智能跟打器 v2) 以 MIT 许可发布，版权与许可全文见仓库根目录的 [LICENSE](LICENSE)。
可执行文件与安装包里包含以下第三方代码与数据，逐一列明来源与许可。

## rust-cn-seg

- **来源**：https://github.com/davideuler/rust-cn-seg
- **许可**：MIT (以上游仓库 README 的「许可证 MIT」声明为准；该仓库本身未附 LICENSE 文件)
- **版权**：rust-cn-seg 的贡献者
- **用途**：`src/cn_seg` 的中文分词算法移植自此项目 —— 词典索引、DAG + 动态规划、
  HMM/Viterbi 未登录词、日期 / 数字 / 英文等特殊模式切分与双向验证的歧义消解。

## jieba

- **来源**：https://github.com/fxsjy/jieba
- **许可**：MIT
- **版权**：Copyright (c) 2013 Sun Junyi
- **用途**：rust-cn-seg 的词典 (`data/dict.txt`) 与 HMM 参数 (`data/prob_emit.json`)
  源自 jieba，本项目沿用同一份数据用于「分词」与「分词乱序」。

## hanyu-explanation

- **来源**：https://github.com/lance-kanglu/hanyu-explanation
- **许可**：ISC (以上游 `package.json` 的 `license` 字段为准)
- **版权**：Lance Kànglù
- **用途**：`src/online/page.rs` 的汉语国学页面选择器、读音与释义解析口径移植自该项目的
  `src/parser.js` 与 `src/selectors.js`；本项目改为 Rust + html5ever 实现，并只保留
  「音」与「释」两部分。

ISC 许可全文：

```text
ISC License

Copyright (c) 2026 Lance Kànglù

Permission to use, copy, modify, and/or distribute this software for any
purpose with or without fee is hereby granted, provided that the above
copyright notice and this permission notice appear in all copies.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES WITH
REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF MERCHANTABILITY
AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR ANY SPECIAL, DIRECT,
INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES WHATSOEVER RESULTING FROM
LOSS OF USE, DATA OR PROFITS, WHETHER IN AN ACTION OF CONTRACT, NEGLIGENCE OR
OTHER TORTIOUS ACTION, ARISING OUT OF OR IN CONNECTION WITH THE USE OR
PERFORMANCE OF THIS SOFTWARE.
```

## Rust 依赖

第三方 crate 的完整清单、各 crate 的版权声明、所采用条款的全文与上游 NOTICE 文件见
[THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md)。该文件由 `utils/gen_licenses.py` 从
`Cargo.lock` 与各 crate 自带的许可文件生成，覆盖 `x86_64-pc-windows-msvc` 目标下实际
参与构建的全部第三方 crate，会随 `LICENSE` 一起放进安装目录。

双许可 (如 `MIT OR Apache-2.0`) 的 crate 一律按 **Apache-2.0** 条款使用，只有 MIT 的按
**MIT**；其余条款 (BSD、ISC、Zlib、Unicode、CC0、MPL、CDLA 等) 按 crate 声明的原文收录，
清单里注明每个 crate 实际采用的条款。

Apache-2.0 §4(d) 要求随二进制保留上游 NOTICE 文件；生成脚本会扫描每个依赖的源码包，
当前依赖里没有 NOTICE 文件，一旦出现会自动收录进 `THIRD_PARTY_LICENSES.md`。

## MIT 许可全文

上列组件 (本项目自身、rust-cn-seg 与 jieba) 的许可均为 MIT，条款如下：

```text
MIT License

Copyright (c) 2026 Lance Kànglù
Copyright (c) 2013 Sun Junyi (jieba)
Copyright (c) rust-cn-seg contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
