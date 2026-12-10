use super::*;

fn drain(pipe: &mut File, output: &mut Vec<u8>, truncated: &mut bool) -> anyhow::Result<()> {
    let count = match crate::child::available(pipe) {
        Ok(count) => count.min(16 * 1024),
        Err(error) if matches!(error.raw_os_error(), Some(109 | 232)) => 0,
        Err(error) => return Err(error.into()),
    } as usize;
    if count == 0 {
        return Ok(());
    }
    let mut bytes = vec![0; count];
    let read = pipe.read(&mut bytes)?;
    let keep = read.min(MAX_OUTPUT.saturating_sub(output.len()));
    output.extend_from_slice(&bytes[..keep]);
    *truncated |= keep < read;
    Ok(())
}

pub(super) fn run(
    command: crate::terminal::Command,
    cancel: &AtomicBool,
    timeout: Duration,
    result: &mut ResultRecord,
) -> anyhow::Result<()> {
    // Normalize override keys before collecting so the last case-insensitive
    // override wins, matching the terminal runner on Windows.
    let env = command
        .env
        .into_iter()
        .map(|(k, v)| (k.to_uppercase(), v))
        .collect();
    let (child, pipes) = Child::spawn_with_env(&command.exe, &command.args, &command.cwd, &env)?;
    result.started_at_ms = Some(now());
    drop(pipes.stdin);
    let (mut stdout, mut stderr) = (pipes.stdout, pipes.stderr);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let start = Instant::now();
    let execution = (|| -> anyhow::Result<Outcome> {
        loop {
            drain(&mut stdout, &mut out, &mut result.output_truncated)?;
            drain(&mut stderr, &mut err, &mut result.output_truncated)?;
            if cancel.load(Ordering::Acquire) {
                return Ok(Outcome::Cancelled);
            }
            if start.elapsed() >= timeout {
                return Ok(Outcome::TimedOut);
            }
            if let Some(code) = child.exit_code()? {
                if child.active_processes()? != 0 {
                    return Ok(Outcome::Descendants(code));
                }
                return Ok(Outcome::Exited(code));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    })();
    if execution.is_err() {
        result.failure_stage = Some(FailureStage::ProcessExecution);
    }
    result.outcome =
        execution.unwrap_or_else(|error| Outcome::Failed(short(&format!("{error:#}"), 2048)));
    // Finish or interrupt the whole Job before checking or deleting the copy.
    let cleanup = (|| -> anyhow::Result<()> {
        child.terminate()?;
        let until = Instant::now() + Duration::from_secs(5);
        while child.active_processes()? != 0 || child.exit_code()?.is_none() {
            anyhow::ensure!(Instant::now() < until, label("review.controlled_cleanup"));
            std::thread::sleep(Duration::from_millis(10));
        }
        // No live writer remains. Drain the bounded OS pipe buffers, even after
        // preview truncation, so final short output is not lost.
        for (pipe, output) in [(&mut stdout, &mut out), (&mut stderr, &mut err)] {
            while crate::child::available(pipe).unwrap_or(0) > 0 {
                anyhow::ensure!(Instant::now() < until, label("review.controlled_cleanup"));
                drain(pipe, output, &mut result.output_truncated)?;
            }
        }
        Ok(())
    })();
    let out = String::from_utf8_lossy(&out);
    let err = String::from_utf8_lossy(&err);
    result.output_truncated |= out.len() > MAX_OUTPUT || err.len() > MAX_OUTPUT;
    result.stdout = short(&out, MAX_OUTPUT);
    result.stderr = short(&err, MAX_OUTPUT);
    if let Err(error) = cleanup {
        result.cleanup_error = Some(short(&format!("{error:#}"), 1024));
    }
    Ok(())
}
