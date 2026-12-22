use std::process::Command;
type LidWarning = (usize, f64, Option<(f64, &'static str)>);
const CLOSED: &str = "合盖";
const OPENED: &str = "开盖";
const SUPPRESS: &str = "KDE跳过";
const ENTRY: &str = "PM进入";
const EXIT: &str = "PM退出";
const WARNING: &str = "固件警告";
const KDE_MSG: &str = "]: Lid action was suppressed because an external monitor is present";
const WARN: &str = "Unexpected lid state reported by firmware";
const GREP: &str = "--grep=Lid closed\\.|Lid opened\\.|Unexpected lid state reported by firmware|PM: suspend (entry|exit)|Lid action was suppressed because an external monitor is present";
const ARGS: [&str; 7] = [
    "-b",
    "--no-pager",
    "-o",
    "short-monotonic",
    "-n",
    "250",
    GREP,
];
#[derive(Clone, Copy, Debug)]
struct Event {
    at: f64,
    kind: &'static str,
}
#[derive(Debug, PartialEq)]
struct Summary {
    close: Option<f64>,
    rep: usize,
    pairs: Vec<f64>,
    unpaired: bool,
    sup: (usize, usize, usize),
    pm: (usize, usize),
    warn: Option<LidWarning>,
}
fn parse_timestamp(line: &str) -> Option<f64> {
    let t = line.trim_start();
    let t = t.strip_prefix('[').unwrap_or(t);
    t.split_whitespace()
        .next()?
        .trim_end_matches(']')
        .parse()
        .ok()
}
fn parse_line(line: &str) -> Option<Event> {
    let at = parse_timestamp(line)?;
    let kernel = line.split_once(" kernel: ").map(|(_, m)| m.trim_end());
    let logind = line.contains(" systemd-logind[");
    let kde = line.contains(" org_kde_powerdevil[");
    let kind = if logind && line.ends_with("]: Lid closed.") {
        CLOSED
    } else if logind && line.ends_with("]: Lid opened.") {
        OPENED
    } else if kde && line.ends_with(KDE_MSG) {
        SUPPRESS
    } else if kernel.is_some_and(|m| m.ends_with(WARN)) {
        WARNING
    } else if kernel.is_some_and(|m| m.starts_with("PM: suspend entry")) {
        ENTRY
    } else if kernel.is_some_and(|m| m.starts_with("PM: suspend exit")) {
        EXIT
    } else {
        return None;
    };
    Some(Event { at, kind })
}
fn analyze_journal(text: &str) -> Summary {
    let mut ev: Vec<Event> = text.lines().filter_map(parse_line).collect();
    ev.sort_by(|a, b| a.at.total_cmp(&b.at));
    let (mut last, mut pending, mut close, mut prev) = (None, None, None, None);
    let (mut closes, mut sups, mut pms) = (Vec::new(), Vec::new(), Vec::new());
    let mut pairs = Vec::new();
    let (mut rep, mut ent, mut ext, mut warns) = (0, 0, 0, 0);
    let mut warn = None;
    for e in &ev {
        if e.kind == CLOSED {
            rep += usize::from(last == Some(CLOSED));
            (last, close, pending) = (Some(CLOSED), Some(e.at), Some(e.at));
            closes.push(e.at);
        } else if e.kind == OPENED {
            rep += usize::from(last == Some(OPENED));
            last = Some(OPENED);
            if let Some(c) = pending.take() {
                pairs.push(e.at - c);
            }
        } else if e.kind == SUPPRESS {
            sups.push(e.at);
        } else if e.kind == ENTRY || e.kind == EXIT {
            ent += usize::from(e.kind == ENTRY);
            ext += usize::from(e.kind == EXIT);
            pms.push(e.at);
        } else if e.kind == WARNING {
            warns += 1;
            warn = Some((warns, e.at, prev.map(|(t, k)| (e.at - t, k))));
        }
        prev = Some((e.at, e.kind));
    }
    let near_close = sups
        .iter()
        .filter(|&&x| closes.iter().any(|&c| x >= c && x - c <= 3.0))
        .count();
    let near_pm = sups
        .iter()
        .filter(|&&x| pms.iter().any(|&p| (x - p).abs() <= 3.0))
        .count();
    Summary {
        close,
        rep,
        pairs,
        unpaired: pending.is_some(),
        sup: (sups.len(), near_close, near_pm),
        pm: (ent, ext),
        warn,
    }
}
fn journal_text() -> Option<String> {
    let out = Command::new("/usr/bin/journalctl")
        .args(ARGS)
        .output()
        .ok()?;
    if !out.status.success() || (!out.stderr.is_empty() && out.stdout.is_empty()) {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}
pub fn report() -> std::io::Result<()> {
    super::line(format_args!("上盖固件警告诊断（只读，最近 250 条）"))?;
    let Some(text) = journal_text() else {
        return super::line(format_args!("Lid 日志不可用（journalctl 未提供可靠记录）"));
    };
    let s = analyze_journal(&text);
    let close = s.close.map_or_else(|| "无".into(), |t| format!("{t:.3}s"));
    let pair = s
        .pairs
        .last()
        .map_or_else(|| "无".into(), |t| format!("{t:.3}s"));
    let (total, near_close, near_pm) = s.sup;
    let extra = ["", "，有未配对合盖"][usize::from(s.unpaired)];
    super::line(format_args!(
        "合盖/开盖: 最近合盖={close}，重复同状态={}，配对={}（最近 {pair}，单调时钟差值不等于睡眠时长）{extra}",
        s.rep,
        s.pairs.len()
    ))?;
    super::line(format_args!(
        "PM 尝试: 进入={}，退出={}（成功次数以 lid 的 success 计数为准）",
        s.pm.0, s.pm.1
    ))?;
    super::line(format_args!(
        "KDE 跳过动作: {total} 次（合盖后3秒内 {near_close}，PM 前后3秒内 {near_pm}）"
    ))?;
    match s.warn {
        None => super::line(format_args!("固件上盖警告: 可见记录中未发现"))?,
        Some((count, at, gap)) => {
            let rel = gap.map_or_else(
                || "此前无可比对事件".into(),
                |(d, k)| format!("距此前最近事件{k} {d:.3}s"),
            );
            let rate = match count {
                1 => "（内核使用 pr_warn_once，条数无法反映发生频率）",
                _ => "",
            };
            super::line(format_args!(
                "固件上盖警告: 最近 @ {at:.3}s，{rel}；共 {count} 次{rate}"
            ))?;
        }
    }
    super::line(format_args!(
        "说明: 仅比对日志与单调时间，不推断原因、不改挂起或合盖动作"
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reverse_order_duplicate_and_suppression() {
        let log = "[30.0] host kernel: PM: suspend entry (deep)\n\
[29.0] host kernel: Unexpected lid state reported by firmware\n\
[27.5] host org_kde_powerdevil[9]: Lid action was suppressed because an external monitor is present\n\
[24.0] host systemd-logind[2]: Lid opened.\n\
[20.0] host systemd-logind[2]: Lid closed.\n\
[19.0] host systemd-logind[2]: Lid closed.\n\
[15.0] host systemd-logind[2]: Lid opened.\n";
        let s = analyze_journal(log);
        assert_eq!(
            (s.close, s.rep, s.pairs.as_slice()),
            (Some(20.0), 1, &[4.0][..])
        );
        assert!(!s.unpaired);
        let expected = ((1, 0, 1), (1, 0), Some((1, 29.0, Some((1.5, SUPPRESS)))));
        assert_eq!((s.sup, s.pm, s.warn), expected);
    }
    #[test]
    fn missing_duplicate_warnings_and_filtering() {
        let s = analyze_journal("[5.0] host systemd-logind[1]: Lid closed.\n");
        assert!(s.unpaired && s.pairs.is_empty() && s.warn.is_none());
        let w = analyze_journal(
            "[12.0] host kernel: Unexpected lid state reported by firmware\n[10.0] host kernel: Unexpected lid state reported by firmware\n",
        );
        assert_eq!(w.warn, Some((2, 12.0, Some((2.0, WARNING)))));
        assert_eq!(parse_timestamp("[ 123.500] x"), Some(123.5));
        assert_eq!(parse_timestamp("no timestamp"), None);
        assert!(parse_line("[3.0] host other: Lid opened.").is_none());
        assert_eq!(
            analyze_journal("[1.0] host kernel: PM: suspend exit\n").pm,
            (0, 1)
        );
    }
}
