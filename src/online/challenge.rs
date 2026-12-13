//! 汉语国学的「安全验证」页：解出工作量证明，拿到放行 cookie。
//!
//! 站点偶尔不返回正文，而是给一张 5 KB 左右的验证页：页面里带一段计算
//! `__hygx_c` cookie 的脚本，脚本从 `k = 0` 开始逐个试，找到第一个让
//! `H(p + k) & mask == 0` 成立的 `k`，把 `k` 拼在固定前缀后面写进 cookie
//! 再刷新。这里用 Rust 做同一件事：算出 `k`，把 cookie 交给调用方重新请求。

use std::fmt::Write as _;

use anyhow::{Result, anyhow, bail};

/// 响应体是不是验证页。
///
/// 正常页面会内联 `window.HYGX` 配置；验证页没有，只有一段挑选 `k` 的脚本。
pub fn is_challenge(html: &str) -> bool {
    !html.contains("window.HYGX") && (html.contains("__hygx_c") || html.contains("正在安全验证"))
}

/// 解出验证页要求的 cookie 值 (形如 `__hygx_c=<前缀><k>`)。
pub fn solve(html: &str) -> Result<String> {
    let challenge = Challenge::parse(html)?;
    let Some(k) = challenge.work() else {
        bail!(
            "汉语国学的安全验证超出计算上限 (maxK = {})",
            challenge.max_k
        );
    };
    Ok(format!("{}{k}", challenge.cookie_prefix))
}

/// 从验证页脚本里抽出来的参数。
struct Challenge<'a> {
    /// `H` 的初始值。
    salt: u32,
    /// `H(p + k) & mask == 0` 里的掩码，位数越多越难算。
    mask: u32,
    /// 计数上限，脚本里写着 `maxK`。
    max_k: u64,
    /// 每个候选值都要拼在 `p` 后面。
    seed: &'a str,
    /// cookie 值的前半段，已经带 `__hygx_c=` 与结尾的点号。
    cookie_prefix: &'a str,
}

impl<'a> Challenge<'a> {
    fn parse(html: &'a str) -> Result<Self> {
        let seed = quoted(html, "var p=\"").ok_or_else(|| anyhow!("验证页缺少 p 参数"))?;
        let cookie_prefix =
            quoted(html, "d.cookie=\"").ok_or_else(|| anyhow!("验证页缺少 cookie 模板"))?;
        if !cookie_prefix.starts_with("__hygx_c=") {
            bail!("验证页的 cookie 模板已变化");
        }
        Ok(Self {
            salt: number(html, "salt=").ok_or_else(|| anyhow!("验证页缺少 salt 参数"))? as u32,
            mask: number(html, "mask=").ok_or_else(|| anyhow!("验证页缺少 mask 参数"))? as u32,
            max_k: number(html, "maxK=").ok_or_else(|| anyhow!("验证页缺少 maxK 参数"))?,
            seed,
            cookie_prefix,
        })
    }

    /// 逐个试 `k`，返回第一个让哈希落进掩码的计数。
    fn work(&self) -> Option<u64> {
        let mut candidate = String::with_capacity(self.seed.len() + 20);
        for k in 0..=self.max_k {
            candidate.clear();
            candidate.push_str(self.seed);
            // 写进 String 比每个候选都 `to_string()` 少一次分配。
            let _ = write!(candidate, "{k}");
            if proof_hash(self.salt, &candidate) & self.mask == 0 {
                return Some(k);
            }
        }
        None
    }
}

/// 验证页脚本里的 `H(s)`：32 位滚动哈希，乘数固定为 65599。
///
/// 与 JS 一致，按 UTF-16 码元逐个混入；这里的输入只有 ASCII，写法不影响结果。
fn proof_hash(salt: u32, input: &str) -> u32 {
    let mut hash = salt;
    for unit in input.encode_utf16() {
        hash = (hash ^ unit as u32).wrapping_mul(65599);
    }
    hash = (hash ^ (hash >> 16)).wrapping_mul(65599);
    hash = (hash ^ (hash >> 13)).wrapping_mul(65599);
    hash ^ (hash >> 16)
}

/// 取标记后面第一个双引号里的内容。
fn quoted<'a>(html: &'a str, marker: &str) -> Option<&'a str> {
    let start = html.find(marker)? + marker.len();
    let rest = &html[start..];
    let end = rest.find('"')?;
    Some(&rest[..end])
}

/// 取 `key` 后面连续的数字。
fn number(html: &str, key: &str) -> Option<u64> {
    let start = html.find(key)? + key.len();
    let digits: String = html[start..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 真实验证页里与计算有关的那一段 (2025 年 12 月抓自 `/zidian/zi-22909`)。
    const CHALLENGE: &str = r#"<script>!function(){var w=window,d=document;var p="5302dd57279f:1797155534:",salt=24573,mask=524287,maxK=20000000,chunk=16384;function H(s){var h=salt>>>0;return h;}function step(){d.cookie="__hygx_c=1797155534.5302dd57279f.Dh_HDqoVYsVXTmsd."+k; Path=/; Max-Age=60; SameSite=Lax; Secure";}}();</script>"#;

    #[test]
    fn detects_the_challenge_page() {
        assert!(is_challenge(CHALLENGE));
        assert!(is_challenge(
            "<title>正在加载 - 汉语国学</title><p>正在安全验证</p>"
        ));
        assert!(!is_challenge(
            "<script>window.HYGX = window.HYGX || {};</script><main>好</main>"
        ));
    }

    #[test]
    fn challenge_parameters_are_read_from_the_script() {
        let challenge = Challenge::parse(CHALLENGE).unwrap();
        assert_eq!(challenge.salt, 24573);
        assert_eq!(challenge.mask, 524287);
        assert_eq!(challenge.max_k, 20_000_000);
        assert_eq!(challenge.seed, "5302dd57279f:1797155534:");
        assert_eq!(
            challenge.cookie_prefix,
            "__hygx_c=1797155534.5302dd57279f.Dh_HDqoVYsVXTmsd."
        );
    }

    /// 哈希要与验证页里的 JS 算出同一个值 (用脚本自身的数据对过)。
    #[test]
    fn proof_hash_matches_the_page_script() {
        assert_eq!(proof_hash(24573, "5302dd57279f:1797155534:0"), 644787989);
        assert_eq!(proof_hash(24573, "5302dd57279f:1797155534:1"), 1403136033);
        assert_eq!(proof_hash(8577, "abc"), 3095062575);
        assert_eq!(proof_hash(0, ""), 0);
    }

    /// 小掩码的解算：找出来的 `k` 必须真的让掩码归零，cookie 是前缀加计数。
    #[test]
    fn solve_returns_a_cookie_that_passes_the_check() {
        let html = r#"<script>var p="seed:",salt=1234,mask=255,maxK=10000;d.cookie="__hygx_c=a.b.c."+k;</script>"#;
        let cookie = solve(html).unwrap();
        let k: u64 = cookie
            .trim_start_matches("__hygx_c=a.b.c.")
            .parse()
            .expect("cookie 以计数结尾");
        assert_eq!(proof_hash(1234, &format!("seed:{k}")) & 255, 0);
        assert_eq!(cookie, format!("__hygx_c=a.b.c.{k}"));
    }

    /// 算不到 (maxK 太小) 要报错，不能编一个 cookie 出去。
    #[test]
    fn solve_reports_when_the_budget_is_exhausted() {
        let html = r#"<script>var p="seed:",salt=1,mask=65535,maxK=1;d.cookie="__hygx_c=a.b.c."+k;</script>"#;
        let error = solve(html).unwrap_err().to_string();
        assert!(error.contains("计算上限"), "{error}");
    }

    /// 验证页换写法 (缺参数、cookie 名改了) 时要明确报错。
    #[test]
    fn malformed_challenges_are_rejected() {
        let no_seed = r#"<script>salt=1,mask=1,maxK=1;d.cookie="__hygx_c=a."+k;</script>"#;
        assert!(solve(no_seed).unwrap_err().to_string().contains("p 参数"));
        let wrong_cookie =
            r#"<script>var p=":",salt=1,mask=1,maxK=1;d.cookie="other=1."+k;</script>"#;
        assert!(
            solve(wrong_cookie)
                .unwrap_err()
                .to_string()
                .contains("cookie 模板")
        );
    }
}
