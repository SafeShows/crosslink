fn main() {
    println!(
        "crosslink-server {} (protocol v{})",
        env!("CARGO_PKG_VERSION"),
        crosslink_protocol::PROTOCOL_VERSION
    );
}
