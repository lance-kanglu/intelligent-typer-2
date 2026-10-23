# 编译脚本：cargo build --release，把可执行文件归拢到 dist\，最后自检 PE 头。
#
# 用法 (在项目根目录)：
#   pwsh -NoProfile -File .\utils\build.ps1
#
# 产物统一放 dist\ 而不是直接用 target\release\：drop.ps1 需要一个稳定的定位点，
# 项目名也从 dist 里的 exe 反推 (只有 exe 名才是要装的东西)。
# 跑完即退、不等待按键 (可能被 install.ps1 串联调用，等待只会挡住无人值守)。

$ErrorActionPreference = 'Stop'
# 子进程 (cargo 与它调用的 rc.exe) 的输出按 UTF-8 不按控制台代码页 (本机 GBK) 解，
# 否则日志里的中文乱码。
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$OutputEncoding = [System.Text.UTF8Encoding]::new($false)

$ScriptRoot = $PSScriptRoot
if ([string]::IsNullOrEmpty($ScriptRoot)) { $ScriptRoot = (Get-Location).ProviderPath }
$ProjectRoot = Split-Path -Parent $ScriptRoot
Set-Location -LiteralPath $ProjectRoot
try { $Host.UI.RawUI.WindowTitle = '智能跟打器 - 编译' } catch { }

if (-not (Test-Path -LiteralPath 'Cargo.toml')) {
    Write-Host "当前目录不像是一个 Rust 项目 (找不到 Cargo.toml) ：$ProjectRoot"
    exit 1
}

# cargo 必须在 Path 上：缺了就给一句人话，别抛「术语不被识别」的裸异常
# (与 drop.ps1 对 7za.exe / Gen-InstallScript3.exe 的口径一致)。
$Cargo = @(
    Get-Command -Name 'cargo' -CommandType Application -ErrorAction SilentlyContinue |
        Select-Object -First 1
)
if ($Cargo.Count -eq 0) {
    Write-Host '没有找到 cargo 这个外部程序 (请安装 Rust 工具链或把它的 bin 目录加进 Path) ！'
    exit 1
}

Write-Host '正在编译 (cargo build --release) . . .'
& cargo build --release
if ($LASTEXITCODE -ne 0) {
    Write-Host "编译失败！cargo 的退出码为 $LASTEXITCODE"
    exit 1
}

# exe 名与版本交给 cargo metadata 解析：让 cargo 自己按 Cargo.toml 的规则理解
# (version.workspace = true、段顺序、多行字符串都不会取错)，不再用正则手啃 TOML。
$MetadataJson = (& cargo metadata --no-deps --locked --format-version 1) -join [Environment]::NewLine
if ($LASTEXITCODE -ne 0) {
    Write-Host "读取 cargo metadata 失败 (退出码 $LASTEXITCODE) ！"
    exit 1
}
$Metadata = $MetadataJson | ConvertFrom-Json
$Manifest = [System.IO.Path]::GetFullPath((Join-Path $ProjectRoot 'Cargo.toml'))
$Package = @($Metadata.packages | Where-Object { $_.manifest_path -eq $Manifest }) | Select-Object -First 1
if ($null -eq $Package) {
    Write-Host "cargo metadata 里没有找到当前包的清单：$Manifest"
    exit 1
}
$Bin = @($Package.targets | Where-Object { $_.kind -contains 'bin' }) | Select-Object -First 1
if ($null -eq $Bin) {
    Write-Host '当前包没有可执行目标 (需要在 Cargo.toml 里声明 [[bin]]) ！'
    exit 1
}
$ExeName = $Bin.name
$CargoVersion = $Package.version

$Exe = Join-Path 'target\release' "$ExeName.exe"
if (-not (Test-Path -LiteralPath $Exe)) {
    Write-Host "编译成功，但找不到产物：$(Join-Path $ProjectRoot $Exe)"
    exit 1
}

if (Test-Path -LiteralPath 'dist') { Remove-Item -LiteralPath 'dist' -Recurse -Force }
$null = New-Item -ItemType Directory -Path 'dist'
Copy-Item -LiteralPath $Exe -Destination (Join-Path 'dist' "$ExeName.exe")

# 许可与第三方声明随产物一起分发：MIT 要求保留版权与许可声明，安装目录里必须有；
# THIRD_PARTY_LICENSES.md 是完整的依赖清单与各项许可全文 (Apache-2.0 §4 的要求)。
foreach ($name in 'LICENSE', 'THIRD_PARTY_NOTICES.md', 'THIRD_PARTY_LICENSES.md') {
    $source = Join-Path $ProjectRoot $name
    if (-not (Test-Path -LiteralPath $source)) {
        Write-Host "缺少 $name，无法随安装包分发许可信息！"
        exit 1
    }
    Copy-Item -LiteralPath $source -Destination (Join-Path 'dist' $name)
}

# PE 头自检：GUI 子系统与图标资源，这两样都属于「丢了也不报错」的东西 ——
# Subsystem 是 3 (控制台) 时双击会多弹一个黑窗口，icon.ico 没被 rc.exe 编进去时
# 标题栏与任务栏是空白的 Windows 默认图标，两种都能编译通过、直到肉眼看出来才发现。
$ExePath = Join-Path $ProjectRoot "dist\$ExeName.exe"
$Bytes = [System.IO.File]::ReadAllBytes($ExePath)
$PeOffset = [System.BitConverter]::ToInt32($Bytes, 0x3C)
if ([System.BitConverter]::ToUInt32($Bytes, $PeOffset) -ne 0x00004550) {
    Write-Host "PE 头自检失败：$ExePath 不是有效的 PE 文件"
    exit 1
}
# Subsystem 在可选头 +68 (PE32 与 PE32+ 同偏移)；数据目录的起点随格式变：
# PE32 (magic 0x10b) 在可选头 +96，PE32+ (0x20b) 在 +112，资源目录是第 3 项 (+16)。
$OptionalHeader = $PeOffset + 24
$Magic = [System.BitConverter]::ToUInt16($Bytes, $OptionalHeader)
if ($Magic -eq 0x20b) {
    $DataDirOffset = $OptionalHeader + 112
} elseif ($Magic -eq 0x10b) {
    $DataDirOffset = $OptionalHeader + 96
} else {
    Write-Host "PE 头自检失败：可选头 magic = 0x$($Magic.ToString('x'))，既不是 PE32 也不是 PE32+。"
    exit 1
}
$Subsystem = [System.BitConverter]::ToUInt16($Bytes, $OptionalHeader + 68)
$ResourceRva = [System.BitConverter]::ToUInt32($Bytes, $DataDirOffset + 16)
if ($Subsystem -ne 2) {
    Write-Host "PE 头自检失败：Subsystem = $Subsystem (Release 应为 2 = GUI)；为 3 说明按控制台子系统链接，双击时会多弹一个黑窗口，检查 src\main.rs 顶部的 windows_subsystem 属性。"
    exit 1
}
if ($ResourceRva -eq 0) {
    Write-Host 'PE 头自检失败：exe 里没有资源目录，图标没编进去 (见 build.rs 与 icon.ico，资源编译需要 MSVC 工具链的 rc.exe) 。'
    exit 1
}

# 版本自检：exe 的 ProductVersion 由 build.rs 从 Cargo.toml 写入，两者必须一致。
$ProductVersion = (Get-Item -LiteralPath $ExePath).VersionInfo.ProductVersion
if ($ProductVersion -ne $CargoVersion) {
    Write-Host "版本自检失败：exe 的 ProductVersion = $ProductVersion，Cargo.toml 的 version = $CargoVersion 。"
    Write-Host '多半是改了版本号却没有重新编译资源，重跑一次 cargo build --release 或检查 build.rs 的 rerun-if-changed 。'
    exit 1
}

# 发布校验：SHA256 随产物一起发，发布页把它贴出去供下载者比对。
$Hash = (Get-FileHash -LiteralPath $ExePath -Algorithm SHA256).Hash
"$Hash  $ExeName.exe" | Set-Content -LiteralPath (Join-Path 'dist' 'SHA256SUMS.txt') -Encoding ASCII

Write-Host ''
Write-Host "编译完成！产物已归拢到：$(Join-Path $ProjectRoot 'dist')"
Get-ChildItem -LiteralPath 'dist' | ForEach-Object { Write-Host "  $($_.Name)" }
Write-Host "自检通过：Subsystem = 2 (GUI)，图标资源已在 (资源目录 RVA = 0x$($ResourceRva.ToString('x')))"
Write-Host "版本自检通过：ProductVersion = $ProductVersion (与 Cargo.toml 一致)"
Write-Host "SHA256：$Hash"
exit 0
