use std::process::exit;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match elle::cli::parse_args(&args) {
        Ok(opts) => exit(elle::cli::run(&opts)),
        Err(e) => {
            eprintln!("{}", e);
            exit(1);
        }
    }
}
