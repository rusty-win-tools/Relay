use super::*;
use rusty_relay_engine::transfer::Control;

struct Browser(mpsc::Sender<Call>);

impl Browser {
    async fn dispatch(
        &self,
        path: &str,
        bytes: &[u8],
        digest: Option<String>,
    ) -> Option<oneshot::Receiver<Reply>> {
        let (response, wait) = oneshot::channel();
        self.0
            .send(Call {
                peer: "127.0.0.1:5100".parse().unwrap(),
                path: path.to_owned(),
                body: Bytes::copy_from_slice(bytes),
                digest,
                response,
            })
            .await
            .ok()?;
        Some(wait)
    }

    async fn request(&self, path: &str, bytes: &[u8], digest: Option<String>) -> Option<Reply> {
        self.dispatch(path, bytes, digest).await?.await.ok()
    }

    async fn post(&self, path: &str) -> Reply {
        self.request(path, &[], None).await.unwrap()
    }
}

#[tokio::test]
async fn browser_only_receives_metadata_after_approval_and_confirms_last_block() {
    let (tx, rx) = mpsc::channel(2);
    let browser = Browser(tx);
    let control = Control::default();
    let link = Link {
        control: &control,
        update: &|_| {},
    };
    let serve = exchange(
        &link,
        Offer::Text("hello".into()),
        rx,
        secret().unwrap(),
        Instant::now() + REVIEW_TIME,
    );
    let client = async {
        let joined = browser
            .post("/join")
            .await
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        let intro: Value = serde_json::from_slice(&joined).unwrap();
        assert!(intro["items"].is_null());
        assert_eq!(browser.post("/status").await.status(), 202);
        control.decide(true);
        let answer = browser
            .post("/status")
            .await
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        assert_eq!(
            serde_json::from_slice::<Value>(&answer).unwrap()["items"][0]["bytes"],
            5
        );
        browser.post("/accept").await;
        let file = browser.post("/read/0").await;
        assert_eq!(
            file.headers()["x-relay-sha256"],
            format!("{:x}", Sha256::digest(b"hello"))
        );
        assert_eq!(
            file.into_body().collect().await.unwrap().to_bytes(),
            "hello"
        );
        browser.post("/finish").await;
        browser.post("/ack").await;
    };
    let (result, ()) = tokio::join!(serve, client);
    assert_eq!(result.unwrap().total, 5);
}

const REVIEW_TIME: Duration = Duration::from_secs(3);

#[tokio::test]
async fn browser_uploads_are_published_only_after_matching_data_and_completion() -> Result<()> {
    for outcome in [
        "decline",
        "wrong digest",
        "cancel",
        "disconnected",
        "lost receipt",
        "finish",
    ] {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
        let control = Control::default();
        let link = Link {
            control: &control,
            update: &|_| {},
        };
        let (tx, rx) = mpsc::channel(2);
        let browser = Browser(tx);
        let serve = exchange(
            &link,
            Offer::Receive(dir.path().to_path_buf()),
            rx,
            secret()?,
            Instant::now() + REVIEW_TIME,
        );
        let client = async {
            browser.post("/join").await;
            browser
                .request(
                    "/offer",
                    br#"[{"parts":["docs","item.txt"],"bytes":3}]"#,
                    None,
                )
                .await
                .unwrap();
            assert_eq!(browser.post("/status").await.status(), 202);
            assert_eq!(dir.path().read_dir().unwrap().count(), 0);
            control.decide(outcome != "decline");
            let response = browser.post("/status").await;
            if outcome == "decline" {
                assert_eq!(response.status(), 403);
                browser.post("/ack").await;
                return;
            }
            let hash = format!("{:x}", Sha256::digest(b"yes"));
            let data = if outcome == "wrong digest" {
                b"bad"
            } else {
                b"yes"
            };
            let sent = browser.request("/write/0", data, Some(hash)).await;
            if outcome == "wrong digest" {
                assert!(sent.is_none());
                return;
            }
            assert_eq!(sent.unwrap().status(), 200);
            if outcome == "cancel" {
                browser.post("/cancel").await;
                return;
            }
            if outcome == "disconnected" {
                drop(browser);
                return;
            }
            if outcome == "lost receipt" {
                drop(browser.dispatch("/finish", &[], None).await.unwrap());
                return;
            }
            browser.post("/finish").await;
            browser.post("/ack").await;
        };
        let (result, ()) = tokio::join!(serve, client);
        if matches!(outcome, "finish" | "lost receipt") {
            let saved = result?.saved.unwrap();
            assert_eq!(std::fs::read(saved.join("docs").join("item.txt"))?, b"yes");
            assert_eq!(dir.path().read_dir()?.count(), 1);
        } else {
            assert!(result.is_err());
            assert_eq!(dir.path().read_dir()?.count(), 0);
        }
    }
    Ok(())
}
