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

## Rust 依赖

第三方 crate 的完整清单见仓库根目录的 `Cargo.lock`，各 crate 的许可声明在其源码包内。
主要 GUI 依赖 `gpui-kit` / `gpui-kit-skeuomorph` 等均为 MIT 或 Apache-2.0。

## MIT 许可全文

上列组件的许可均为 MIT，条款如下：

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
