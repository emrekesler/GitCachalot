use super::*;
use std::sync::Arc;

#[test]
fn browser_pages_are_self_contained() {
    use crate::i18n::Lang;
    for (file, name, state) in [
        ("github", "github", "ok"),
        ("bitbucket", "bitbucket", "ok"),
        ("cancel", "github", "denied"),
        ("error", "bitbucket", "failed"),
    ] {
        let page = browser_page(name, Lang::Tr) + &end_page(state);
        assert!(!page.contains("{{"));
        assert!(page.contains("data:image/png;base64,"));
        assert!(!page.contains("src=\"https:"));
        if std::env::var_os("GC_PREVIEW_PAGES").is_some() {
            let dir =
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/oauth-pages");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(format!("{file}.html")), page).unwrap();
        }
    }
}

#[test]
fn browser_returns_to_the_expected_loopback_address() {
    for name in ["github", "bitbucket"] {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let send = |path: &str, host: &str| {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
            write!(s, "GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
            let mut result = String::new();
            s.read_to_string(&mut result).unwrap();
            assert!(result.contains("Cache-Control: no-store"));
            assert!(result.contains("Content-Type: text/html"));
            assert!(result.contains("script-src 'sha256-"));
            assert!(result.contains("history.replaceState"));
            assert!(!result.contains("demo_ticket"));
            result
        };
        let guard = Arc::new(());
        let session = Arc::downgrade(&guard);
        let worker = std::thread::spawn(move || wait_for_ticket(listener, name, &session, Ok));
        let host = format!("127.0.0.1:{port}");
        let path = format!("/oauth/{name}?ticket=demo_ticket-1");
        assert!(send(&path, "example.test").contains("400 Bad Request"));
        assert!(send("/oauth/unknown?ticket=ignored", &host).contains("400 Bad Request"));
        let page = send(&path, &host);
        assert!(page.contains("200 OK") && page.contains("result ok"));
        assert_eq!(worker.join().unwrap().unwrap(), "demo_ticket-1");
    }
}

#[test]
fn cancelled_attempts_stop_listening() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    assert!(wait_for_ticket(listener, "github", &Weak::new(), Ok).is_err());
    assert!(TcpListener::bind(addr).is_ok());
}

#[test]
fn manual_tokens_do_not_trigger_refresh() {
    let value = access_with(
        || Some("manual".into()),
        || unreachable!(),
        |_| unreachable!(),
        |_| unreachable!(),
    );
    assert_eq!(value.unwrap().as_deref(), Some("manual"));
    assert!(parse("gc-oauth-v1:invalid").is_err());
}

#[cfg(windows)]
#[test]
fn concurrent_requests_rotate_the_refresh_token_once() {
    use std::sync::{
        Barrier, Mutex,
        atomic::{AtomicUsize, Ordering},
    };
    let file = tempfile::NamedTempFile::new().unwrap();
    let stored = Mutex::new(
        Grant {
            access_token: "old".into(),
            refresh_token: "first".into(),
            expires_at: 0,
        }
        .encode()
        .unwrap(),
    );
    let barrier = Barrier::new(2);
    let calls = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                let token = access_with(
                    || Some(stored.lock().unwrap().clone()),
                    || {
                        barrier.wait();
                        Ok(file.reopen().unwrap())
                    },
                    |refresh| {
                        assert_eq!(refresh, "first");
                        calls.fetch_add(1, Ordering::SeqCst);
                        Ok(Grant {
                            access_token: "new".into(),
                            refresh_token: "second".into(),
                            expires_at: i64::MAX,
                        })
                    },
                    |value| {
                        *stored.lock().unwrap() = value.to_owned();
                        Ok(())
                    },
                )
                .unwrap();
                assert_eq!(token.as_deref(), Some("new"));
            });
        }
    });
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        parse(&stored.lock().unwrap())
            .unwrap()
            .unwrap()
            .refresh_token,
        "second"
    );
}
