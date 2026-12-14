use std::collections::HashMap;
use std::sync::Arc;
use wtransport::{Connection, Endpoint, Identity, ServerConfig};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // create new server with a self-signed certificate

    println!("Starting server...");

    let identity = Identity::self_signed(["localhost", "127.0.0.1", "::1"])?;
    let server = Endpoint::server(
        ServerConfig::builder()
            .with_bind_default(4433)
            .with_identity(identity)
            .build(),
    )?;

    // really long definition that makes a mutex-wrapped hashmap of room code strings + vectors of connections, so I use typedefs
    // for readability here.

    type ArcOfAMutex<T> = Arc<tokio::sync::Mutex<T>>;
    type Room = Vec<Arc<Connection>>;

    let rooms: ArcOfAMutex<HashMap<Vec<u8>, Room>> =
        Arc::new(tokio::sync::Mutex::new(HashMap::new()));

    println!("Started server");

    loop {
        let incoming = server.accept().await;
        let rooms = Arc::clone(&rooms);

        tokio::spawn(async move {
            /* =======================
             * Thread for each client
             * ==================== */

            println!("Recieved connection");

            let req = incoming.await?;
            let conn = Arc::new(req.accept().await?);
            let mut tcp = conn.accept_bi().await?;

            println!("Created TCP connection: {}", conn.remote_address());

            // create buffer and get room join message
            let mut buffer = vec![0; 65536].into_boxed_slice();
            let Some(bytes_read) = tcp.1.read(&mut buffer).await? else {
                println!("No request recieved");
                return Ok(());
            };
            let room_code = buffer[..bytes_read].to_vec();

            rooms
                .lock()
                .await
                .entry(room_code.clone())
                .or_insert_with(Vec::new)
                .push(Arc::clone(&conn));

            while let Ok(dgram) = conn.receive_datagram().await {
                let payload = dgram.payload();

                for other in rooms
                    .lock()
                    .await
                    .entry(room_code.clone())
                    .or_insert_with(Vec::new)
                    .iter()
                {
                    if !Arc::ptr_eq(other, &conn) {
                        // one broken peer shouldn't kill this sender
                        let _ = other.send_datagram(&payload);
                    }
                }
            }

            println!("Client disconnected: {}", conn.remote_address());

            rooms
                .lock()
                .await
                .entry(room_code)
                .or_insert_with(Vec::new)
                .retain(|c| !Arc::ptr_eq(c, &conn));

            Ok::<_, anyhow::Error>(())
        });
    }
}
