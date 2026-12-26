mod app;
mod assistant;
mod http;
mod imports;
mod mcp;
mod model;
mod privacy;
mod server;
mod store;
mod traffic;

fn main() -> anyhow::Result<()> {
    app::start()
}
