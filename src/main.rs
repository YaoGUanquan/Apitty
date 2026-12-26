mod app;
mod http;
mod mcp;
mod model;
mod privacy;
mod server;
mod store;

fn main() -> anyhow::Result<()> {
    app::start()
}
