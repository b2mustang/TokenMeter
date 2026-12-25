use std::process::ExitCode;
use tokenmeter_claude::collector::{Error, run};

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Error::Arguments) => {
            eprintln!(
                "Usage: tokenmeter-claude init DIR | capture DIR SOURCE | read DIR SOURCE | watch DIR SOURCE | revoke DIR SOURCE | reconcile VERSION ABSOLUTE_JSONL"
            );
            ExitCode::from(2)
        }
        Err(error) => {
            eprintln!("TokenMeter: {error:?}");
            ExitCode::FAILURE
        }
    }
}
