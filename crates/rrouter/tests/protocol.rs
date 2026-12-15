//! Router behaviour against in-memory peers (one stands in for the MCU's serial link), compared with
//! internal/msgpackrouter/router.go and its router_test.go.

mod common;

use std::rc::Rc;
use std::time::Duration;

use common::*;
use rmpv::Value as V;
use rrouter::api::Api;
use rrouter::router::Router;
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use tokio::task::LocalSet;

type TestPeer = Peer<ReadHalf<DuplexStream>, WriteHalf<DuplexStream>>;

fn router() -> Rc<Router> {
    Router::new(Api::new(None, None))
}

fn connect(r: &Rc<Router>, name: &str) -> TestPeer {
    let (ours, theirs) = tokio::io::duplex(1 << 20);
    let (rd, wr) = tokio::io::split(theirs);
    r.accept(rd, wr, name, false);
    let (rd, wr) = tokio::io::split(ours);
    Peer::new(rd, wr)
}

async fn local<F: std::future::Future<Output = ()>>(f: F) {
    LocalSet::new().run_until(f).await;
}

#[tokio::test]
async fn mcu_provides_clients_call_with_remapped_ids() {
    local(async {
        let r = router();
        let mut mcu = connect(&r, "mcu");
        let mut a = connect(&r, "a");
        let mut b = connect(&r, "b");
        assert_eq!(ok(mcu.call(1, "$/register", vec![V::from("mcu/ping")]).await), V::Boolean(true));

        // both clients use the same msgid 77; the MCU sees router ids 1 and 2
        a.send(req(77, "mcu/ping", vec![V::from("a"), V::F32(0.5)])).await;
        let first = mcu.recv_raw().await;
        b.send(req(77, "mcu/ping", vec![V::from("b")])).await;
        let second = mcu.recv().await;
        // params are forwarded byte for byte: the f32 stays an f32 (0xca)
        let first_v = dec(&first);
        assert_eq!(first_v, req(1, "mcu/ping", vec![V::from("a"), V::F32(0.5)]));
        assert!(first.windows(5).any(|w| w == [0xca, 0x3f, 0, 0, 0]), "f32 kept: {first:x?}");
        assert_eq!(second, req(2, "mcu/ping", vec![V::from("b")]));

        // answer out of order
        mcu.send(resp(2, V::Nil, V::from("for b"))).await;
        mcu.send(resp(1, V::Nil, V::from("for a"))).await;
        assert_eq!(b.recv().await, resp(77, V::Nil, V::from("for b")));
        assert_eq!(a.recv().await, resp(77, V::Nil, V::from("for a")));
    })
    .await;
}

#[tokio::test]
async fn mcu_calls_a_linux_provider() {
    local(async {
        let r = router();
        let mut mcu = connect(&r, "mcu");
        let mut app = connect(&r, "app");
        assert_eq!(ok(app.call(9, "$/register", vec![V::from("linux/add")]).await), V::Boolean(true));
        mcu.send(req(5, "linux/add", vec![V::from(2), V::from(3)])).await;
        let got = app.recv().await;
        assert_eq!(got, req(1, "linux/add", vec![V::from(2), V::from(3)]));
        app.send(resp(1, V::Nil, V::from(5))).await;
        assert_eq!(mcu.recv().await, resp(5, V::Nil, V::from(5)));
        // an error answer is passed through unchanged
        mcu.send(req(6, "linux/add", vec![])).await;
        let _ = app.recv().await;
        app.send(resp(2, rerr(1, "bad args"), V::Nil)).await;
        assert_eq!(mcu.recv().await, resp(6, rerr(1, "bad args"), V::Nil));
    })
    .await;
}

#[tokio::test]
async fn notifications_forwarded_byte_exact_or_dropped() {
    local(async {
        let r = router();
        let mut mcu = connect(&r, "mcu");
        let mut app = connect(&r, "app");
        assert_eq!(ok(app.call(1, "$/register", vec![V::from("test")]).await), V::Boolean(true));
        // router_test.go's "complicatedObject": a map with a float64, nil, nested array and map
        let obj: &[u8] = &[
            0x91, 0x87, 0xA3, 0x69, 0x6E, 0x74, 0x01, 0xA5, 0x66, 0x6C, 0x6F, 0x61, 0x74, 0xCB, 0x3F, 0xE0, 0, 0, 0, 0, 0,
            0, 0xA7, 0x62, 0x6F, 0x6F, 0x6C, 0x65, 0x61, 0x6E, 0xC3, 0xA4, 0x6E, 0x75, 0x6C, 0x6C, 0xC0, 0xA6, 0x73, 0x74,
            0x72, 0x69, 0x6E, 0x67, 0xA7, 0x66, 0x6F, 0x6F, 0x20, 0x62, 0x61, 0x72, 0xA5, 0x61, 0x72, 0x72, 0x61, 0x79,
            0x92, 0xA3, 0x66, 0x6F, 0x6F, 0xA3, 0x62, 0x61, 0x72, 0xA6, 0x6F, 0x62, 0x6A, 0x65, 0x63, 0x74, 0x82, 0xA3,
            0x66, 0x6F, 0x6F, 0x01, 0xA3, 0x62, 0x61, 0x7A, 0xCB, 0x3F, 0xE0, 0, 0, 0, 0, 0, 0,
        ];
        let mut frame = vec![0x93, 0x02, 0xa4, b't', b'e', b's', b't'];
        frame.extend_from_slice(obj);
        for _ in 0..10 {
            mcu.send_raw(&frame).await;
            assert_eq!(app.recv_raw().await, frame);
        }
        // nobody registered "lost": the notification disappears, the link keeps working
        mcu.send(note("lost", vec![V::from(1)])).await;
        assert_eq!(ok(mcu.call(2, "$/version", vec![]).await), V::from("0.11.0"));
        assert!(app.recv_raw_timeout(Duration::from_millis(100)).await.is_none());
    })
    .await;
}

#[tokio::test]
async fn register_unregister_reset_rules() {
    local(async {
        let r = router();
        let mut a = connect(&r, "a");
        let mut b = connect(&r, "b");
        assert_eq!(ok(a.call(1, "$/register", vec![V::from("ping")]).await), V::Boolean(true));
        assert_eq!(ok(a.call(2, "$/register", vec![V::from("ping")]).await), V::Boolean(true), "own route again");
        assert_eq!(b.call(1, "$/register", vec![V::from("ping")]).await.0, rerr(5, "route already exists: ping"));
        assert_eq!(b.call(2, "$/unregister", vec![V::from("ping")]).await.0, rerr(4, "route not registered by this client: ping"));
        assert_eq!(b.call(3, "$/register", vec![V::from(1)]).await.0, rerr(1, "invalid params: expected string, got int8"));
        assert_eq!(b.call(4, "$/register", vec![V::from("x"), V::from("y")]).await.0, rerr(1, "invalid params: only one param is expected, got 2"));
        assert_eq!(b.call(5, "$/reset", vec![V::from(1)]).await.0, rerr(1, "invalid params: no params are expected"));
        assert_eq!(b.call(6, "nope", vec![]).await.0, rerr(2, "method nope not available"));
        assert_eq!(ok(a.call(3, "$/register", vec![V::from("pong")]).await), V::Boolean(true));
        assert_eq!(ok(a.call(4, "$/unregister", vec![V::from("pong")]).await), V::Boolean(true));
        assert_eq!(b.call(7, "pong", vec![]).await.0, rerr(2, "method pong not available"));
        assert_eq!(ok(a.call(5, "$/reset", vec![]).await), V::Boolean(true));
        assert_eq!(b.call(8, "ping", vec![]).await.0, rerr(2, "method ping not available"));
        assert_eq!(ok(b.call(9, "$/register", vec![V::from("ping")]).await), V::Boolean(true), "free again after reset");
        assert_eq!(ok(a.call(6, "$/version", vec![]).await), V::from("0.11.0"));
    })
    .await;
}

#[tokio::test]
async fn disconnect_drops_routes() {
    local(async {
        let r = router();
        let mut a = connect(&r, "a");
        {
            let mut p = connect(&r, "provider");
            assert_eq!(ok(p.call(1, "$/register", vec![V::from("svc")]).await), V::Boolean(true));
            assert!(r.route_owner("svc").is_some());
        } // provider hangs up
        for _ in 0..50 {
            if r.route_owner("svc").is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(a.call(1, "svc", vec![]).await.0, rerr(2, "method svc not available"));
        assert_eq!(r.connection_count(), 1);
    })
    .await;
}

#[tokio::test]
async fn max_msg_size_on_requests_and_responses() {
    local(async {
        let r = router();
        let mut small = connect(&r, "small"); // accepts at most 128-byte messages
        let mut big = connect(&r, "big");
        assert_eq!(small.call(1, "$/setMaxMsgSize", vec![V::from(127)]).await.0, rerr(1, "invalid params: max buffer size must be greater than 127"));
        assert_eq!(small.call(2, "$/setMaxMsgSize", vec![V::from("x")]).await.0, rerr(1, "invalid params: expected int, got string"));
        assert_eq!(ok(small.call(3, "$/setMaxMsgSize", vec![V::from(128)]).await), V::Boolean(true));
        assert_eq!(ok(small.call(4, "$/register", vec![V::from("n")]).await), V::Boolean(true));
        assert_eq!(ok(big.call(1, "$/register", vec![V::from("blob")]).await), V::Boolean(true));

        // a request larger than "small" allows never reaches it; the caller gets error 6
        let (e, _) = big.call(2, "n", vec![V::from("x".repeat(200))]).await;
        assert_eq!(e, rerr(6, "message size exceeds the limit"));
        // a small one does; the rejected one used up id 1 (Go's sendRequest takes the id before
        // the size check fails)
        big.send(req(3, "n", vec![V::from("y")])).await;
        assert_eq!(small.recv().await, req(2, "n", vec![V::from("y")]));
        small.send(resp(2, V::Nil, V::Boolean(true))).await;
        assert_eq!(big.recv().await, resp(3, V::Nil, V::Boolean(true)));

        // a response larger than "small" allows becomes error 6 for it
        small.send(req(5, "blob", vec![])).await;
        let fwd = big.recv().await;
        let rid = fwd.as_array().unwrap()[1].as_u64().unwrap();
        big.send(resp(rid, V::Nil, V::Binary(vec![0; 160]))).await;
        assert_eq!(small.recv().await, resp(5, rerr(6, "message size exceeds the limit"), V::Nil));
        // notifications over the limit are dropped
        assert_eq!(ok(small.call(6, "$/register", vec![V::from("note")]).await), V::Boolean(true));
        big.send(note("note", vec![V::from("z".repeat(300))])).await;
        big.send(note("note", vec![V::from("ok")])).await;
        assert_eq!(small.recv().await, note("note", vec![V::from("ok")]));
        // $/setMaxMsgSize as a notification works too
        big.send(note("$/setMaxMsgSize", vec![V::from(200)])).await;
        small.send(req(7, "blob", vec![])).await;
        let fwd = big.recv().await;
        let rid = fwd.as_array().unwrap()[1].as_u64().unwrap();
        big.send(resp(rid, V::Nil, V::Binary(vec![1; 100]))).await;
        assert_eq!(small.recv().await, resp(7, V::Nil, V::Binary(vec![1; 100])));
    })
    .await;
}

#[tokio::test]
async fn invalid_packets_are_skipped_garbage_ends_the_connection() {
    local(async {
        let r = router();
        let mut a = connect(&r, "a");
        let mut other = connect(&r, "other");
        a.send(V::from(5)).await; // not an array
        a.send(V::Array(vec![V::from(9), V::from(1), V::from(1)])).await; // unknown type
        a.send(V::Array(vec![V::from(0), V::from(1), V::from("m"), V::Nil])).await; // params not an array
        a.send(resp(4242, V::Nil, V::Nil)).await; // response nobody asked for
        a.send(note("$/version", vec![])).await; // internal method as notification: no answer
        assert_eq!(ok(a.call(1, "$/version", vec![]).await), V::from("0.11.0"));
        // bytes that are not MessagePack end this connection, not the router
        a.send_raw(&[0xc1]).await;
        assert!(a.closed().await);
        assert_eq!(ok(other.call(1, "$/version", vec![]).await), V::from("0.11.0"));
    })
    .await;
}

#[tokio::test]
async fn oversized_message_ends_only_that_connection() {
    local(async {
        let r = router();
        let mut a = connect(&r, "a");
        let mut other = connect(&r, "other");
        // a 2 MiB string header: larger than the 1 MiB limit
        a.send_raw(&[0x94, 0x00, 0x01, 0xdb, 0x00, 0x20, 0x00, 0x00]).await;
        assert!(a.closed().await);
        assert_eq!(ok(other.call(1, "$/version", vec![]).await), V::from("0.11.0"));
    })
    .await;
}

#[tokio::test]
async fn random_garbage_never_panics() {
    local(async {
        let r = router();
        let mut seed: u64 = 0x1234_5678_9abc_def0;
        for round in 0..200 {
            let mut a = connect(&r, "fuzz");
            let mut junk = Vec::new();
            for _ in 0..(round % 40 + 1) {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                junk.push(seed as u8);
            }
            a.send_raw(&junk).await;
            drop(a);
        }
        let mut b = connect(&r, "b");
        assert_eq!(ok(b.call(1, "$/version", vec![]).await), V::from("0.11.0"));
    })
    .await;
}

#[tokio::test]
async fn slow_provider_does_not_block_other_routes() {
    local(async {
        let r = router();
        let mut slow = connect(&r, "slow");
        let mut fast = connect(&r, "fast");
        let mut client = connect(&r, "client");
        assert_eq!(ok(slow.call(1, "$/register", vec![V::from("slow")]).await), V::Boolean(true));
        assert_eq!(ok(fast.call(1, "$/register", vec![V::from("fast")]).await), V::Boolean(true));
        client.send(req(1, "slow", vec![])).await; // never answered in this test
        let _ = slow.recv().await;
        client.send(req(2, "fast", vec![])).await;
        let f = fast.recv().await;
        let rid = f.as_array().unwrap()[1].as_u64().unwrap();
        fast.send(resp(rid, V::Nil, V::from("quick"))).await;
        assert_eq!(client.recv().await, resp(2, V::Nil, V::from("quick")));
    })
    .await;
}
