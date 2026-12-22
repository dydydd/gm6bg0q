use std::{fs, io, path::Path, process::Command};
const CPU: &str = "/sys/devices/system/cpu/cpu0/cpufreq";
const WMI_DEVICES: &str = "/sys/bus/wmi/devices";
const SYSTEMCTL: &str = "/usr/bin/systemctl";
const SMI: &str = "/usr/bin/nvidia-smi";
const UNITS: [&str; 4] = [
    "cpu-profile.service",
    "cpu-profile-resume.service",
    "power-profiles-daemon",
    "nvidia-powerd.service",
];
const PROPS: [&str; 4] = ["ActiveState", "SubState", "UnitFileState", "ExecStart"];
const OFFICE_WARN: &str =
    "警告: 检测到独立 cpu-profile max 策略，EC office 无法说明当前 CPU 功耗上限";
const MAX_WARN: &str = "注意: 检测到独立 cpu-profile max 策略，实际功耗须另行采样";

#[derive(Clone, Default)]
struct Svc([Option<String>; 4]);
impl Svc {
    fn is_active(&self) -> bool {
        self.0[0].as_deref() == Some("active")
    }
}
#[derive(Default)]
struct Diag {
    ec: [Option<String>; 4],
    cpu: [Option<String>; 3],
    svcs: Vec<(String, Svc)>,
    gpu: Option<Vec<[String; 6]>>,
    warnings: Vec<&'static str>,
}

fn read_at(path: &Path) -> Option<String> {
    let s = fs::read_to_string(path).ok()?.trim().to_owned();
    (!s.is_empty()).then_some(s)
}
fn read_join(dir: &Path, name: &str) -> Option<String> {
    read_at(&dir.join(name))
}
fn parse_show(text: &str) -> Svc {
    let mut s = Svc::default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let Some(i) = PROPS.iter().position(|p| *p == k) else {
            continue;
        };
        let v = v.trim();
        if i < 3 {
            s.0[i] = Some(v.to_owned());
            continue;
        }
        match &mut s.0[3] {
            Some(old) => {
                old.push('\n');
                old.push_str(v);
            }
            None => s.0[3] = Some(v.to_owned()),
        }
    }
    s
}
fn show(cmd: &Path, unit: &str) -> Svc {
    let p = "ActiveState,SubState,UnitFileState,ExecStart";
    let out = Command::new(cmd)
        .args(["show", "--no-pager", "-p", p, unit])
        .output()
        .ok();
    match out {
        Some(o) if o.status.success() => parse_show(&String::from_utf8_lossy(&o.stdout)),
        _ => Svc::default(),
    }
}
fn parse_argv(raw: &str) -> Option<Vec<String>> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut token = false;
    let mut quoted = false;
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        match c {
            '"' => {
                quoted = !quoted;
                token = true;
            }
            '\\' => {
                cur.push(*chars.get(i)?);
                i += 1;
                token = true;
            }
            c if c.is_whitespace() && !quoted => {
                if token {
                    args.push(std::mem::take(&mut cur));
                    token = false;
                }
            }
            c => {
                cur.push(c);
                token = true;
            }
        }
    }
    if quoted {
        return None;
    }
    if token {
        args.push(cur);
    }
    Some(args)
}
fn exec_is_smu_max(exec: &str) -> bool {
    exec.split([';', '\n']).any(|part| {
        let Some(argv) = part.trim().strip_prefix("argv[]=") else {
            return false;
        };
        let Some(args) = parse_argv(argv) else {
            return false;
        };
        args.len() == 2 && args[0] == "/usr/local/bin/cpu-profile" && args[1] == "max"
    })
}
fn make_warnings(p: Option<&str>, svc: Option<&Svc>) -> Vec<&'static str> {
    let on = svc.is_some_and(|s| s.is_active() && s.0[3].as_deref().is_some_and(exec_is_smu_max));
    if !on {
        return Vec::new();
    }
    let office = matches!(p, Some(x) if x.trim() == "0" || x.trim().eq_ignore_ascii_case("office"));
    if office {
        vec![OFFICE_WARN]
    } else {
        vec![MAX_WARN]
    }
}
fn gpu_value(raw: &str) -> String {
    let Ok(v) = raw.trim().parse::<f64>() else {
        return "unknown".into();
    };
    if !v.is_finite() || v < 0.0 {
        return "unknown".into();
    }
    if v == 0.0 {
        return "0".into();
    }
    format!("{v}")
}
fn parse_gpu_row(line: &str) -> Option<[String; 6]> {
    let vals: Vec<String> = line.split(',').map(gpu_value).collect();
    vals.try_into().ok()
}
fn smi(cmd: &Path) -> Option<Vec<[String; 6]>> {
    let q = "--query-gpu=power.draw,utilization.gpu,power.limit,power.default_limit,power.max_limit,temperature.gpu";
    let out = Command::new(cmd)
        .args([q, "--format=csv,noheader,nounits"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let rows: Vec<[String; 6]> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(parse_gpu_row)
        .collect();
    (!rows.is_empty()).then_some(rows)
}
fn collect() -> Diag {
    let ec = super::discover(Path::new(WMI_DEVICES))
        .ok()
        .map(|dir| ["profile", "pl1", "pl2", "pl4"].map(|n| read_join(&dir, n)))
        .unwrap_or_default();
    let cpu = [
        "scaling_governor",
        "energy_performance_preference",
        "scaling_max_freq",
    ]
    .map(|n| read_join(Path::new(CPU), n));
    let svcs: Vec<_> = UNITS
        .iter()
        .map(|u| ((*u).to_owned(), show(Path::new(SYSTEMCTL), u)))
        .collect();
    let cpu_svc = svcs
        .iter()
        .find(|(u, _)| u == "cpu-profile.service")
        .map(|(_, s)| s);
    let warnings = make_warnings(ec[0].as_deref(), cpu_svc);
    Diag {
        ec,
        cpu,
        svcs,
        gpu: smi(Path::new(SMI)),
        warnings,
    }
}
fn unknown(v: &Option<String>) -> &str {
    v.as_deref().filter(|s| !s.is_empty()).unwrap_or("unknown")
}
fn profile_label(v: &Option<String>) -> &str {
    match unknown(v) {
        "0" | "office" => "office",
        "1" | "balance" | "gaming" => "balance",
        "2" | "turbo" => "turbo",
        other => other,
    }
}
fn render(d: &Diag) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let ec = &d.ec;
    let e = [
        profile_label(&ec[0]),
        unknown(&ec[1]),
        unknown(&ec[2]),
        unknown(&ec[3]),
    ];
    let _ = writeln!(
        out,
        "EC: 档位={} PL={}/{}/{} (EC 覆盖，非实测)",
        e[0], e[1], e[2], e[3]
    );
    let (c, u) = (&d.cpu, unknown);
    let freq = u(&c[2]);
    let freq = if freq == "unknown" {
        freq.to_owned()
    } else {
        format!("{freq}kHz")
    };
    let _ = writeln!(out, "CPU0: 调速={} EPP={} max={}", u(&c[0]), u(&c[1]), freq);
    for (unit, s) in &d.svcs {
        let max = s.0[3].as_deref().is_some_and(exec_is_smu_max);
        let _ = writeln!(
            out,
            "服务 {}: ActiveState={} SubState={} UnitFileState={} 配置含cpu-profile-max={}",
            unit,
            u(&s.0[0]),
            u(&s.0[1]),
            u(&s.0[2]),
            max
        );
    }
    let with_unit = |v: &str, unit: &str| {
        if v == "unknown" {
            v.to_owned()
        } else {
            format!("{v}{unit}")
        }
    };
    match &d.gpu {
        Some(rows) => {
            for (i, r) in rows.iter().enumerate() {
                let _ = writeln!(
                    out,
                    "GPU{}: 功耗={} limit={} default={} max={} 利用率={} 温度={}",
                    i,
                    with_unit(&r[0], "W"),
                    with_unit(&r[2], "W"),
                    with_unit(&r[3], "W"),
                    with_unit(&r[4], "W"),
                    with_unit(&r[1], "%"),
                    with_unit(&r[5], "°C")
                );
            }
        }
        None => {
            let _ = writeln!(out, "GPU: unknown (nvidia-smi 不可用)");
        }
    }
    for w in &d.warnings {
        let _ = writeln!(out, "{w}");
    }
    out
}

#[doc = "Report read-only power policy and measured limit diagnostics."]
pub fn report() -> io::Result<()> {
    let text = render(&collect());
    super::line(format_args!("{}", text.trim_end()))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn svc(active: &str, exec: &str) -> Svc {
        Svc([Some(active.into()), None, None, Some(exec.into())])
    }
    #[test]
    fn warning_decisions() {
        let max = "argv[]=/usr/local/bin/cpu-profile max";
        assert!(exec_is_smu_max(
            "ExecStart={ path=/usr/local/bin/cpu-profile ; argv[]=/usr/local/bin/cpu-profile max ; ignore_errors=no }"
        ));
        assert!(exec_is_smu_max(
            "argv[]=\"/usr/local/bin/cpu-profile\" \"max\""
        ));
        assert!(exec_is_smu_max(&format!(
            "argv[]=/usr/bin/other max\n{max}"
        )));
        assert!(!exec_is_smu_max(
            "argv[]=/usr/local/bin/cpu-profile balanced"
        ));
        assert!(!exec_is_smu_max("argv[]=/usr/bin/other max"));
        for bad in [
            "argv[]=/usr/local/bin/cpu-profile max --flag",
            "argv[]=/usr/local/bin/cpu-profile max extra",
            "argv[]=/usr/local/bin/cpu-profile max2",
            "argv[]=/usr/local/bin/cpu-profile --flag max",
            "argv[]=/usr/bin/cpu-profile max",
            "argv[]=\"/usr/local/bin/cpu-profile max\"",
            "argv[]=\"/usr/local/bin/cpu-profile\" \"max extra\"",
            "argv[]=/usr/local/bin/cpu-profile",
            "argv[]=\"/usr/local/bin/cpu-profile max",
        ] {
            assert!(!exec_is_smu_max(bad), "{bad}");
        }
        assert_eq!(
            make_warnings(Some("0"), Some(&svc("active", max))),
            vec![OFFICE_WARN]
        );
        assert_eq!(
            make_warnings(Some("office"), Some(&svc("active", max))),
            vec![OFFICE_WARN]
        );
        assert_eq!(
            make_warnings(Some("1"), Some(&svc("active", max))),
            vec![MAX_WARN]
        );
        let exited = Svc([
            Some("active".into()),
            Some("exited".into()),
            Some("enabled".into()),
            Some(max.into()),
        ]);
        assert_eq!(make_warnings(Some("0"), Some(&exited)), vec![OFFICE_WARN]);
        let mut inactive = exited.clone();
        inactive.0[0] = Some("inactive".into());
        assert!(make_warnings(Some("0"), Some(&inactive)).is_empty());
        assert!(make_warnings(Some("0"), Some(&svc("inactive", max))).is_empty());
        assert!(
            make_warnings(
                Some("0"),
                Some(&svc("active", "argv[]=/usr/local/bin/cpu-profile balanced"))
            )
            .is_empty()
        );
        assert!(
            make_warnings(
                Some("0"),
                Some(&svc(
                    "active",
                    "argv[]=/usr/local/bin/cpu-profile max --flag"
                ))
            )
            .is_empty()
        );
        assert!(make_warnings(Some("0"), None).is_empty());
    }
    #[test]
    fn fields_and_services() {
        let s = parse_show(
            "ActiveState=active\nSubState=running\nUnitFileState=enabled\nExecStart=a\nExecStart=b\n",
        );
        assert!(s.is_active());
        assert_eq!(
            (s.0[1].as_deref(), s.0[2].as_deref(), s.0[3].as_deref()),
            (Some("running"), Some("enabled"), Some("a\nb"))
        );
        let empty = parse_show("");
        assert!(!empty.is_active());
        assert_eq!(
            (unknown(&empty.0[0]), unknown(&empty.0[3])),
            ("unknown", "unknown")
        );
        assert_eq!(
            (
                profile_label(&Some("0".into())),
                profile_label(&Some("2".into()))
            ),
            ("office", "turbo")
        );
        assert_eq!(read_at(Path::new("/definitely/missing/gm6bg0q")), None);
        let row = parse_gpu_row("35.5, 10, 80, 70, 100, 55").unwrap();
        let d = Diag {
            ec: [
                Some("0".into()),
                Some("0".into()),
                Some("0".into()),
                Some("0".into()),
            ],
            cpu: [
                Some("powersave".into()),
                Some("power".into()),
                Some("2000000".into()),
            ],
            svcs: vec![(
                "cpu-profile.service".into(),
                svc(
                    "active",
                    "ExecStart={ path=/secret/bin ; argv[]=/usr/local/bin/cpu-profile max ; ignore_errors=no } TOPSECRET",
                ),
            )],
            gpu: Some(vec![row]),
            warnings: vec![OFFICE_WARN],
        };
        let text = render(&d);
        assert!(text.contains("档位=office PL=0/0/0"));
        assert!(text.contains("调速=powersave EPP=power max=2000000kHz"));
        assert!(text.contains("服务 cpu-profile.service: ActiveState=active"));
        assert!(text.contains("配置含cpu-profile-max=true"));
        assert!(text.contains("功耗=35.5W limit=80W default=70W max=100W 利用率=10% 温度=55°C"));
        assert!(text.contains(OFFICE_WARN));
        assert!(!text.to_lowercase().contains("serial"));
        for secret in [
            "ExecStart",
            "/usr/local/bin/cpu-profile",
            "argv[]",
            "TOPSECRET",
            "/secret/bin",
        ] {
            assert!(!text.contains(secret), "{secret}");
        }
    }
    #[test]
    fn gpu_missing_and_no_service() {
        let row = parse_gpu_row("[N/A], 0, 80, 70, 100, [N/A]").unwrap();
        assert_eq!((row[0].as_str(), row[5].as_str()), ("unknown", "unknown"));
        assert!(parse_gpu_row("1,2,3").is_none());
        let d = Diag {
            gpu: None,
            ..Diag::default()
        };
        let text = render(&d);
        assert!(text.contains("档位=unknown PL=unknown/unknown/unknown"));
        assert!(text.contains("调速=unknown EPP=unknown max=unknown"));
        assert!(text.contains("GPU: unknown"));
        assert!(!text.contains("服务 "));
        assert!(!text.contains("unknownW"));
        assert!(!text.contains("unknown%"));
        assert!(!text.contains("unknown°C"));
    }
    #[test]
    fn unsupported_gpu_fields_are_sanitized() {
        let row =
            parse_gpu_row("[Not Supported], [N/A], 80, 70, <b>100</b>, [Unknown Error]").unwrap();
        assert_eq!(
            row,
            [
                "unknown".to_string(),
                "unknown".to_string(),
                "80".to_string(),
                "70".to_string(),
                "unknown".to_string(),
                "unknown".to_string(),
            ]
        );
        let row = parse_gpu_row("35.5, 10, 80, 70, 100, 55").unwrap();
        let d = Diag {
            gpu: Some(vec![
                parse_gpu_row("[Not Supported], [N/A], 80, 70, <b>100</b>, [Unknown Error]")
                    .unwrap(),
                row,
            ]),
            ..Diag::default()
        };
        let text = render(&d);
        assert!(text.contains(
            "GPU0: 功耗=unknown limit=80W default=70W max=unknown 利用率=unknown 温度=unknown"
        ));
        assert!(
            text.contains("GPU1: 功耗=35.5W limit=80W default=70W max=100W 利用率=10% 温度=55°C")
        );
        for leaked in [
            "Not Supported",
            "N/A",
            "Unknown Error",
            "<b>",
            "unknownW",
            "unknown%",
            "unknown°C",
        ] {
            assert!(!text.contains(leaked), "{leaked}");
        }
    }
}
