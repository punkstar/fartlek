//! Where metrics are served (MET-1).

use fartlek_core::metrics::Listen;
use rusqlite::OptionalExtension;

use crate::values::wrong;
use crate::{Result, Store};

impl Store {
    /// The address that was chosen. `None` while metrics are off.
    pub async fn metrics(&self) -> Result<Option<Listen>> {
        self.read("read where metrics are served in Fartlek's database", |t| {
            let listen = t.query_row("SELECT listen FROM metrics", [], |row| {
                let listen: String = row.get(0)?;
                // What is too much for a real machine was refused before it got here.
                Listen::parse(&listen)
                    .or_else(|_| Listen::parse_simulated(&listen))
                    .map_err(|error| wrong(0, &error))
            });
            listen.optional()
        })
        .await
    }

    pub async fn save_metrics(&self, listen: Option<Listen>) -> Result<()> {
        let what = "record where metrics are served in Fartlek's database";
        self.write(what, move |t| {
            t.execute("DELETE FROM metrics", [])?;
            if let Some(listen) = listen {
                let sql = "INSERT INTO metrics (one, listen) VALUES (1, ?1)";
                t.execute(sql, [listen.to_string()])?;
            }
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn met_1_where_metrics_are_served_survives_the_daemon() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = Store::open(dir.path()).await.unwrap();
        assert_eq!(store.metrics().await, Ok(None));
        for listen in ["192.168.1.7:9000", "127.0.0.1:0", "[::1]:10062"] {
            let listen = Listen::parse_simulated(listen).or_else(|_| Listen::parse(listen));
            let listen = Some(listen.unwrap());
            store.save_metrics(listen).await.unwrap();
            let again = Store::open(dir.path()).await.unwrap();
            assert_eq!(again.metrics().await, Ok(listen));
        }
        store.save_metrics(None).await.unwrap();
        assert_eq!(store.metrics().await, Ok(None));
    }
}
