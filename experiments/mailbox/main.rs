fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args.is_empty() {
        irc_mailbox::demo();
        return;
    }
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "Could not start mailbox runtime.")
        .and_then(|rt| rt.block_on(irc_mailbox::run_service(&args)));
    if let Err(reason) = result {
        eprintln!("{reason}");
        std::process::exit(1);
    }
}
