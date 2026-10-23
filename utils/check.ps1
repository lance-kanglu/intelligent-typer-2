# 本地检查脚本：依次跑 cargo fmt --check、cargo clippy --all-targets --locked -- -D warnings、
# cargo test --locked。Clippy 警告按失败处理；cargo fmt 不接受 --locked，锁文件漂移由后两步发现。
# 只在本机执行，不接任何托管 CI (见 TODO.md 的 R-1)。
#
# 用法 (在项目根目录)：
#   pwsh -NoProfile -File .\utils\check.ps1
#
# 顺序执行、遇到第一个失败就停下，退出码沿用失败那一步的退出码，方便脚本串联。

$ErrorActionPreference = 'Stop'
# 子进程输出按 UTF-8 解，否则中文报错在 GBK 控制台上是乱码。
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$OutputEncoding = [System.Text.UTF8Encoding]::new($false)

$ScriptRoot = $PSScriptRoot
if ([string]::IsNullOrEmpty($ScriptRoot)) { $ScriptRoot = (Get-Location).ProviderPath }
$ProjectRoot = Split-Path -Parent $ScriptRoot
Set-Location -LiteralPath $ProjectRoot
try { $Host.UI.RawUI.WindowTitle = '智能跟打器 - 本地检查' } catch { }

if (-not (Test-Path -LiteralPath 'Cargo.toml')) {
    Write-Host "当前目录不像是一个 Rust 项目 (找不到 Cargo.toml) ：$ProjectRoot"
    exit 1
}

$Cargo = @(
    Get-Command -Name 'cargo' -CommandType Application -ErrorAction SilentlyContinue |
        Select-Object -First 1
)
if ($Cargo.Count -eq 0) {
    Write-Host '没有找到 cargo 这个外部程序 (请安装 Rust 工具链或把它的 bin 目录加进 Path) ！'
    exit 1
}

Write-Host '==> cargo fmt --check'
& cargo fmt --check
if ($LASTEXITCODE -ne 0) {
    Write-Host "格式检查没有通过 (cargo fmt --check 退出码 $LASTEXITCODE)，先跑一次 cargo fmt 。"
    exit $LASTEXITCODE
}

Write-Host '==> cargo clippy --all-targets --locked -- -D warnings'
& cargo clippy --all-targets --locked -- -D warnings
if ($LASTEXITCODE -ne 0) {
    Write-Host "Clippy 没有通过 (退出码 $LASTEXITCODE)，警告即失败，按上面的提示逐条处理。"
    exit $LASTEXITCODE
}

Write-Host '==> cargo test --locked'
& cargo test --locked
if ($LASTEXITCODE -ne 0) {
    Write-Host "测试没有通过 (退出码 $LASTEXITCODE)。"
    exit $LASTEXITCODE
}

Write-Host ''
Write-Host '本地检查全部通过：格式、Clippy 与测试都没有问题。'
exit 0
