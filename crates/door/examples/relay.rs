//! A relay on this computer, for tests: `cargo run -p trine-door --example relay 127.0.0.1:7477`. It has
//! no HTTPS, so it isn't one to use for real.
use iroh_relay::server::{RelayConfig, Server, ServerConfig};

#[tokio::main]
async fn main() {
    let address = std::env::args().nth(1).expect("such as 127.0.0.1:7477");
    let address: std::net::SocketAddr = address.parse().expect("an address with a port");
    let mut config = ServerConfig::default();
    config.relay = Some(RelayConfig::new(address));
    let _server = Server::spawn(config).await.expect("it starts");
    println!("http://{address}");
    std::future::pending::<()>().await;
}
