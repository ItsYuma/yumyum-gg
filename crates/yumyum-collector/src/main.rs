fn main() {
    let args = match yumyum_collector::Args::parse(std::env::args()) {
        Ok(args) => args,
        Err(err) => {
            eprintln!("yumyum-collector: {err}");
            eprintln!("Run yumyum-collector --help for usage.");
            std::process::exit(2);
        }
    };
    if args.help {
        print!("{}", yumyum_collector::HELP);
        return;
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("yumyum-collector: {err}");
            std::process::exit(1);
        }
    };
    if let Err(err) = runtime.block_on(yumyum_collector::run(args)) {
        eprintln!("yumyum-collector: {err:#}");
        std::process::exit(1);
    }
}
