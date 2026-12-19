use std::process::ExitCode;

#[tokio::main]
async fn main() -> ExitCode {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let args = match fulc::args::parse_args(raw_args) {
        Ok(args) => args,
        Err(error) => {
            eprintln!(
                "error: {error}\n\n{}",
                fulc::args::usage(fulc::headless::BIN_NAME)
            );
            return ExitCode::from(2);
        }
    };

    if args.help {
        println!("{}", fulc::args::usage(fulc::headless::BIN_NAME));
        return ExitCode::SUCCESS;
    }
    if args.version {
        println!("{} {}", fulc::headless::BIN_NAME, env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }

    match fulc::headless::run(args).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::from(1)
        }
    }
}
