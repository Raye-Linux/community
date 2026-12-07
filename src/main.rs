use std::net::SocketAddr;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use raye_community::{router, AppState, Config, MIGRATOR};
use sqlx::postgres::PgPoolOptions;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt().with_env_filter(
        tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
    ).init();
    if std::env::args().nth(1).as_deref() == Some("keygen") {
        // A new ticket key pair: the seed goes to the account server only.
        let key = ed25519_dalek::SigningKey::generate(&mut rand::rngs::OsRng);
        println!("RAYE_ACCOUNT_COMMUNITY_KEY={}", URL_SAFE_NO_PAD.encode(key.to_bytes()));
        println!("RAYE_COMMUNITY_TICKET_PUBKEY={}", URL_SAFE_NO_PAD.encode(key.verifying_key().to_bytes()));
        return;
    }
    let config = match Config::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("raye-community: {e}");
            std::process::exit(2);
        }
    };
    let db = PgPoolOptions::new().max_connections(16).connect(&config.database_url).await.expect("database");
    MIGRATOR.run(&db).await.expect("migrations");
    let listen = config.listen;
    let state = AppState::new(db, config);
    raye_community::media::spawn_purge_loop(state.clone());
    let listener = tokio::net::TcpListener::bind(listen).await.expect("listen");
    tracing::info!(%listen, "raye-community listening");
    axum::serve(listener, router(state).into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(async { let _ = tokio::signal::ctrl_c().await; })
        .await
        .expect("serve");
}
