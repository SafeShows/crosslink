fn main() {
    println!(
        "crosslink-bot {} (protocol v{})",
        env!("CARGO_PKG_VERSION"),
        crosslink_protocol::PROTOCOL_VERSION
    );
}
