use crate::effects::Effect;
use std::{
    io::{self, Read},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const PERIOD: Duration = Duration::from_millis(500);

fn play(
    effect: Effect,
    mut elapsed: impl FnMut() -> Duration,
    mut wait: impl FnMut(Duration),
    cancelled: &AtomicBool,
    mut write: impl FnMut(u32) -> io::Result<()>,
) -> io::Result<usize> {
    let duration = Duration::from_secs(effect.seconds().into());
    let mut frames = 0;
    let mut last = None;
    loop {
        let at = elapsed();
        if at >= duration || cancelled.load(Ordering::Acquire) {
            break;
        }
        let color = effect.frame(at.as_millis() as u64);
        if last.is_none_or(|prev| !effect.same_output(prev, color)) {
            write(color)?;
            last = Some(color);
            frames += 1;
        }
        // Slow EC operations can skip frames. Never issue a catch-up burst.
        wait(PERIOD);
    }
    if last.is_some_and(|prev| prev != effect.base()) {
        write(effect.base())?;
        frames += 1;
    }
    Ok(frames)
}

pub fn run(dev: &Path, effect: Effect, session: bool) -> io::Result<()> {
    let cancelled = Arc::new(AtomicBool::new(false));
    if session {
        use io::Write;
        super::line(format_args!("RGB_READY"))?;
        io::stdout().flush()?;
        let mut first = [0; 1];
        io::stdin().read_exact(&mut first)?;
        if first != [1] {
            return Err(io::Error::other("无效灯效会话"));
        }
        let stop = cancelled.clone();
        thread::spawn(move || {
            // Any extra input, EOF (including a closed GUI), or read error stops the effect.
            let _ = io::stdin().read(&mut [0; 1]);
            stop.store(true, Ordering::Release);
        });
    }
    let _owner = super::lock("gm6bg0q-rgb.lock")?;
    let started = Instant::now();
    let frames = play(
        effect,
        || started.elapsed(),
        thread::sleep,
        &cancelled,
        |color| {
            let _guard = super::lock("gm6bg0q.lock")?;
            if super::number(dev, "manual_active")? != 0
                || !matches!(super::number(dev, "brightness")?, 1..=4)
            {
                return Err(io::Error::other("需要已开启背光并退出手动风扇控制"));
            }
            super::submit(dev, "rgb", color)
        },
    )?;
    if frames == 0 {
        return Err(io::Error::other("灯效已取消，未发送颜色"));
    }
    let outcome = if cancelled.load(Ordering::Acquire) {
        "已停止"
    } else {
        "已结束"
    };
    super::line(format_args!(
        "灯效{outcome}，已提交 {frames} 帧，最后提交 #{:06x}，实体颜色需目视确认",
        effect.base()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::Pattern;
    use std::cell::Cell;
    #[test]
    fn no_burst_on_a_slow_bus_stop_returns_to_base_and_fault_is_not_retried() {
        let effect = Effect::new(Pattern::Cycle, 0x22d3ee, 0xff00, 12).unwrap();
        for mode in 0..4 {
            let now = Cell::new(Duration::ZERO);
            let cancel = AtomicBool::new(mode == 3);
            let mut log = Vec::new();
            let result = play(
                effect,
                || now.get(),
                |delay| now.set(now.get() + delay),
                &cancel,
                |color| {
                    log.push((now.get(), color));
                    now.set(now.get() + Duration::from_millis(600));
                    if log.len() == 3 {
                        if mode == 1 {
                            cancel.store(true, Ordering::Release);
                        }
                        if mode == 2 {
                            return Err(io::Error::other("EC busy"));
                        }
                    }
                    Ok(())
                },
            );
            assert!(
                log.windows(2)
                    .all(|w| w[1].0 - w[0].0 >= Duration::from_millis(1100))
            );
            match mode {
                0 => {
                    assert_eq!(log.last().unwrap().1, effect.base());
                    assert!(log.len() <= 12);
                }
                1 => {
                    assert_eq!(result.unwrap(), 4);
                    assert_eq!(log[3].1, effect.base());
                }
                2 => {
                    assert!(result.is_err());
                    assert_eq!(log.len(), 3);
                }
                _ => assert!(log.is_empty()),
            }
        }
    }
}
