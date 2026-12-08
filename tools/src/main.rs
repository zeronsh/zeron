mod comments;
mod files;
mod kinds;
mod lint;
mod patch;
mod rules;

use std::io::Read;
use std::process::ExitCode;

fn pre_push() -> Result<bool, String> {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).map_err(|error| error.to_string())?;
    let mut pushed: Vec<&str> = input
        .lines()
        .filter_map(|line| line.split(' ').nth(1))
        .filter(|object| object.chars().any(|digit| digit != '0'))
        .collect();
    pushed.sort_unstable();
    pushed.dedup();
    let mut clean = true;
    for object in pushed {
        clean &= lint::run(&["--rev".to_owned(), object.to_owned()])?;
    }
    Ok(clean)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let ran = match args.first().map(String::as_str) {
        Some("lint") => lint::run(&args[1..]),
        Some("pre-push") => pre_push(),
        _ => {
            eprintln!("usage: ./x <lint [--rev <commit>] [paths] | pre-push>");
            return ExitCode::from(2);
        }
    };
    match ran {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("x: {error}");
            ExitCode::from(2)
        }
    }
}
