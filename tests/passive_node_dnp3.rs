//! A passive node of a redundant pair sends no DNP3 control to an outstation.
//! A test binary of its own, because the node role is process-wide.

#![cfg(feature = "dnp3")]

use std::time::Duration;

use tokio::net::TcpListener;
use voltrus::dnp3::application::{Control, Crob};
use voltrus::dnp3::master::{Dnp3MasterSession, OperateMode};
use voltrus::dnp3::outstation::{OutstationConfig, serve};

#[tokio::test]
async fn a_passive_node_refuses_dnp3_controls_and_an_active_one_operates() {
    let cfg = OutstationConfig {
        event_period: None,
        ..OutstationConfig::default()
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (master, outstation) = (cfg.master_address, cfg.address);
    let handle = serve(listener, cfg).await;
    let mut session = Dnp3MasterSession::connect("127.0.0.1", port, master, outstation)
        .await
        .unwrap();
    session.set_response_timeout(Duration::from_secs(3));
    let close = Control::Crob {
        index: 1,
        crob: Crob::latch(true),
    };

    voltrus::node_role::set(false, true);
    for mode in [OperateMode::SelectBeforeOperate, OperateMode::DirectOperate] {
        let r = session.operate(close, mode).await.unwrap();
        assert!(!r.success, "{mode:?} must be refused on a passive node");
        assert_eq!(
            r.error.as_deref(),
            Some(voltrus::node_role::NOT_ACTIVE_MESSAGE)
        );
    }
    assert!(
        !handle.read(|db| db.binary_outputs[1]),
        "the outstation saw no control"
    );

    voltrus::node_role::set(true, false);
    let r = session
        .operate(close, OperateMode::SelectBeforeOperate)
        .await
        .unwrap();
    assert!(r.success, "{r:?}");
    assert!(handle.read(|db| db.binary_outputs[1]));
}
