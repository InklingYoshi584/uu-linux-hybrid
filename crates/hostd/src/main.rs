use std::io;

fn main() -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    match (args.next().as_deref(), args.next()) {
        (Some("--version"), None) => {
            println!("uu-linux-hybrid-hostd {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        (Some("serve"), None) => uu_linux_hybrid_hostd::helper(false),
        (Some("cleanup"), None) => uu_linux_hybrid_hostd::cleanup_service(),
        _ => Err(io::Error::other("由 systemd 调用，参数为 serve 或 cleanup")),
    }
}
