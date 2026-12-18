use std::time::Duration;

use hbb_common::futures_util::{SinkExt, StreamExt};
use hbb_common::protobuf::{Message, UnknownValueRef};
use hbb_common::rendezvous_proto::{
    rendezvous_message::Union, FetchLocalAddr, KeyExchange, NatType, PunchHole, PunchHoleRequest,
    PunchHoleSent, RegisterPk, RelayResponse, RendezvousMessage, RequestRelay,
};
use hbb_common::tcp::{new_listener, FramedStream};
use hbb_common::tokio;
use hbb_common::{AddrMangle, ResultType};
use serde_json::{json, Value};
use sodiumoxide::crypto::{box_, secretbox, sign};
use tokio::net::{TcpStream, UdpSocket};

const TARGET: &str = "wire-target-001";
const FIELD: u32 = 120;
const API: &str = "http://api:21114";
const RENDEZVOUS: &str = "hbbs-wire:21116";
const WS_SECRET: &str = "wire-test-managed-ws-secret-0123456789";
// Documentation-range address standing in for the browser's public IP, as
// reported by the WSS reverse proxy in X-Real-IP.
const WEB_IP: &str = "198.51.100.23";
const WS_READ_TIMEOUT: Duration = Duration::from_secs(8);

async fn connect(host: &str) -> ResultType<FramedStream> {
    let socket = TcpStream::connect(host).await?;
    let address = socket.local_addr()?;
    Ok(FramedStream::from(socket, address))
}

async fn read(socket: &mut FramedStream) -> ResultType<RendezvousMessage> {
    let bytes = socket
        .next_timeout(8_000)
        .await
        .ok_or_else(|| hbb_common::anyhow::anyhow!("rendezvous response timed out"))??;
    Ok(RendezvousMessage::parse_from_bytes(&bytes)?)
}

// Same signed rendezvous key exchange as the pinned official controlling client.
async fn secured(server_key: &sign::PublicKey, rendezvous: &str) -> ResultType<FramedStream> {
    let mut socket = FramedStream::new(rendezvous, None, 8_000).await?;
    let Some(Union::KeyExchange(offer)) = read(&mut socket).await?.union else {
        hbb_common::bail!("expected signed key exchange");
    };
    let server_box = sign::verify(&offer.keys[0], server_key)
        .ok()
        .and_then(|key| box_::PublicKey::from_slice(&key))
        .unwrap();
    let (public, secret) = box_::gen_keypair();
    let symmetric = secretbox::gen_key();
    let code = box_::seal(
        &symmetric.0,
        &box_::Nonce([0; box_::NONCEBYTES]),
        &server_box,
        &secret,
    );
    let mut msg = RendezvousMessage::new();
    msg.set_key_exchange(KeyExchange {
        keys: vec![public.0.to_vec().into(), code.into()],
        ..Default::default()
    });
    socket.send(&msg).await?;
    socket.set_key(symmetric);
    Ok(socket)
}

fn signed(secret: &sign::SecretKey, purpose: &str, payload: Value) -> Value {
    let timestamp = chrono::Utc::now().timestamp();
    let nonce = uuid::Uuid::new_v4().to_string();
    let payload = base64::encode(serde_json::to_vec(&payload).unwrap());
    let message =
        format!("rustdesk-managed-v1\n{purpose}\n{TARGET}\n{timestamp}\n{nonce}\n{payload}");
    let signature = base64::encode(sign::sign_detached(message.as_bytes(), secret).to_bytes());
    json!({"id": TARGET, "timestamp": timestamp, "nonce": nonce, "payload": payload, "signature": signature})
}

fn permit(msg: &impl Message, server_key: &sign::PublicKey) -> Value {
    let Some(UnknownValueRef::LengthDelimited(bytes)) = msg.unknown_fields().get(FIELD) else {
        panic!("controlled-side message omitted the permit");
    };
    let verified = sign::verify(bytes, server_key).unwrap();
    serde_json::from_slice(
        verified
            .strip_prefix(b"rustdesk-managed-connection-v1\n")
            .unwrap(),
    )
    .unwrap()
}

async fn udp_reply(socket: &UdpSocket) -> ResultType<RendezvousMessage> {
    let mut bytes = [0; 65535];
    let size = tokio::time::timeout(Duration::from_secs(8), socket.recv(&mut bytes)).await??;
    Ok(RendezvousMessage::parse_from_bytes(&bytes[..size])?)
}

async fn check_direct_tcp(
    server_key: &sign::PublicKey,
    registered: &UdpSocket,
    operator: &str,
    license: &str,
) -> ResultType<()> {
    let mut controller = secured(server_key, "hbbs-direct:21116").await?;
    let mut request = PunchHoleRequest {
        id: TARGET.to_owned(),
        token: operator.to_owned(),
        licence_key: license.to_owned(),
        nat_type: NatType::ASYMMETRIC.into(),
        ..Default::default()
    };
    // The official 1.5.5 controller advertises UDP via field 7.
    request
        .mut_unknown_fields()
        .add_varint(7, registered.local_addr()?.port().into());
    let mut packet = RendezvousMessage::new();
    packet.set_punch_hole_request(request);
    controller.send(&packet).await?;

    let Some(Union::PunchHole(punch)) = udp_reply(registered).await?.union else {
        hbb_common::bail!("expected a non-LAN punch");
    };
    assert_eq!(permit(&punch, server_key)["kind"], "punch");
    assert!(
        punch.unknown_fields().get(4).is_none(),
        "no UDP port selected"
    );
    assert_eq!(
        AddrMangle::decode(&punch.socket_addr),
        controller.local_addr()
    );

    let mut target = secured(server_key, RENDEZVOUS).await?;
    let target_addr = target.local_addr();
    assert_eq!(target_addr.ip(), registered.local_addr()?.ip());
    assert_ne!(controller.local_addr().ip(), target_addr.ip());
    let listener = new_listener(target_addr, true).await?;
    packet.set_punch_hole_sent(PunchHoleSent {
        socket_addr: punch.socket_addr,
        id: TARGET.to_owned(),
        relay_server: punch.relay_server,
        nat_type: NatType::ASYMMETRIC.into(),
        ..Default::default()
    });
    target.send(&packet).await?;

    let Some(Union::PunchHoleResponse(response)) = read(&mut controller).await?.union else {
        hbb_common::bail!("expected a TCP punch response");
    };
    assert!(!response.is_local());
    assert!(
        response.unknown_fields().get(9).is_none(),
        "response must use TCP"
    );
    assert_eq!(AddrMangle::decode(&response.socket_addr), target_addr);

    let controller_addr = controller.local_addr();
    let mut direct = FramedStream::new(target_addr, Some(controller_addr), 8_000).await?;
    let (accepted, source) =
        tokio::time::timeout(Duration::from_secs(8), listener.accept()).await??;
    assert_eq!(source, controller_addr);
    let mut accepted = FramedStream::from(accepted, target_addr);
    direct.send_raw(b"controller data".to_vec()).await?;
    assert_eq!(
        accepted.next_timeout(8_000).await.unwrap()?.as_ref(),
        b"controller data"
    );
    accepted.send_raw(b"target data".to_vec()).await?;
    assert_eq!(
        direct.next_timeout(8_000).await.unwrap()?.as_ref(),
        b"target data"
    );
    Ok(())
}

type WsStream = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>;

// Connect the way the TLS-terminating reverse proxy would: it injects the
// shared secret, asserts HTTPS, and reports the browser's real IP.
async fn ws_connect(
    url: &str,
    secret: Option<&str>,
    proto: &str,
    real_ip: &str,
) -> ResultType<WsStream> {
    // Start from the URL so the standard upgrade headers (host, key,
    // version) are generated, then add the proxy-injected headers.
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let mut request = url.into_client_request()?;
    let headers = request.headers_mut();
    headers.insert("x-forwarded-proto", proto.parse().unwrap());
    headers.insert("x-real-ip", real_ip.parse().unwrap());
    if let Some(secret) = secret {
        headers.insert("x-managed-ws-secret", secret.parse().unwrap());
    }
    let (stream, _) = tokio_tungstenite::connect_async(request).await?;
    Ok(stream)
}

async fn ws_send(stream: &mut WsStream, msg: &RendezvousMessage) -> ResultType<()> {
    stream
        .send(tungstenite::Message::Binary(msg.write_to_bytes()?))
        .await?;
    Ok(())
}

async fn ws_read_next(stream: &mut WsStream) -> ResultType<RendezvousMessage> {
    loop {
        let message = stream
            .next()
            .await
            .ok_or_else(|| hbb_common::anyhow::anyhow!("websocket closed"))??;
        match message {
            tungstenite::Message::Binary(bytes) => {
                return Ok(RendezvousMessage::parse_from_bytes(&bytes)?);
            }
            tungstenite::Message::Ping(payload) => {
                stream.send(tungstenite::Message::Pong(payload)).await?;
            }
            tungstenite::Message::Pong(_) => {}
            other => hbb_common::bail!("unexpected websocket frame: {other:?}"),
        }
    }
}

async fn ws_try_read(
    stream: &mut WsStream,
    timeout: Duration,
) -> ResultType<Option<RendezvousMessage>> {
    match tokio::time::timeout(timeout, ws_read_next(stream)).await {
        Ok(message) => message.map(Some),
        Err(_) => Ok(None),
    }
}

async fn ws_read(stream: &mut WsStream) -> ResultType<RendezvousMessage> {
    ws_try_read(stream, WS_READ_TIMEOUT)
        .await?
        .ok_or_else(|| hbb_common::anyhow::anyhow!("websocket read timed out"))
}

fn punch_request(token: &str, license: &str) -> RendezvousMessage {
    let mut packet = RendezvousMessage::new();
    packet.set_punch_hole_request(PunchHoleRequest {
        id: TARGET.to_owned(),
        token: token.to_owned(),
        licence_key: license.to_owned(),
        ..Default::default()
    });
    packet
}

async fn authorized_ws_punch(
    stream: &mut WsStream,
    registered: &UdpSocket,
    operator: &str,
    license: &str,
    controller: &str,
) -> ResultType<PunchHole> {
    ws_send(stream, &punch_request(operator, license)).await?;
    let reply = tokio::select! {
        reply = udp_reply(registered) => reply.map_err(|error| {
            hbb_common::anyhow::anyhow!(
                "web controller {controller} punch reply wait failed: {error:#}"
            )
        })?,
        unexpected = ws_read(stream) => {
            let unexpected = unexpected.map_err(|error| {
                hbb_common::anyhow::anyhow!(
                    "web controller {controller} read failed while waiting for its punch reply: {error:#}"
                )
            })?;
            hbb_common::bail!(
                "authorized websocket {controller} received an unexpected message: {unexpected:?}"
            );
        }
    };
    match reply.union {
        Some(Union::PunchHole(punch)) => Ok(punch),
        other => {
            hbb_common::bail!(
                "expected the authorized websocket {controller} punch response, got {other:?}"
            );
        }
    }
}

async fn check_websocket(
    http: &reqwest::Client,
    server_key: &sign::PublicKey,
    device: &sign::SecretKey,
    registered: &UdpSocket,
    operator: &str,
    license: &str,
) -> ResultType<()> {
    // Direct or spoofed proxy handshakes must be refused before any
    // rendezvous message is processed.
    for (secret, proto) in [
        (None, "https"),
        (Some("attacker-guessed-secret-value-012345"), "https"),
        (Some(WS_SECRET), "http"),
    ] {
        assert!(
            ws_connect("ws://hbbs-wire:21118/ws/id", secret, proto, WEB_IP)
                .await
                .is_err(),
            "unverified websocket handshake must be rejected"
        );
    }
    assert!(
        ws_connect("ws://hbbr:21119/ws/relay", None, "https", WEB_IP)
            .await
            .is_err(),
        "unverified relay websocket handshake must be rejected"
    );

    // An unauthenticated guest is denied by the same authorize path as
    // native controllers (this device does not allow guest access).
    let mut guest = ws_connect(
        "ws://hbbs-wire:21118/ws/id",
        Some(WS_SECRET),
        "https",
        WEB_IP,
    )
    .await?;
    ws_send(&mut guest, &punch_request("", license)).await?;
    let denied = ws_read(&mut guest).await?;
    assert!(
        !denied.punch_hole_response().other_failure.is_empty(),
        "guest websocket punch must be denied"
    );

    // A disabled device is denied even for an authorized operator.
    post(
        http,
        &format!("/api/devices/{TARGET}/disable"),
        Some(operator),
        json!({}),
    )
    .await?;
    let mut disabled = ws_connect(
        "ws://hbbs-wire:21118/ws/id",
        Some(WS_SECRET),
        "https",
        WEB_IP,
    )
    .await?;
    ws_send(&mut disabled, &punch_request(operator, license)).await?;
    let denied = ws_read(&mut disabled).await?;
    assert!(
        !denied.punch_hole_response().other_failure.is_empty(),
        "disabled device must be denied over websocket"
    );
    post(
        http,
        &format!("/api/devices/{TARGET}/enable"),
        Some(operator),
        json!({}),
    )
    .await?;

    // WebSocket punches require a live relay; the API relay health probe
    // runs every five seconds and hbbr started just before this check, so
    // give it time to report online. Registration stays within its
    // thirty-second window.
    tokio::time::sleep(Duration::from_secs(12)).await;

    // Two simultaneous controllers behind the same public IP get distinct
    // synthetic rendezvous addresses, so their sessions cannot collide.
    let mut web_a = ws_connect(
        "ws://hbbs-wire:21118/ws/id",
        Some(WS_SECRET),
        "https",
        WEB_IP,
    )
    .await?;
    let mut web_b = ws_connect(
        "ws://hbbs-wire:21118/ws/id",
        Some(WS_SECRET),
        "https",
        WEB_IP,
    )
    .await?;
    // Keep both WebSocket connections open to exercise simultaneous sessions,
    // but pair each request with its UDP reply before sending the next one.
    // The target shares one UDP socket, so replies to concurrent requests can
    // arrive in either order and cannot identify which WebSocket they belong to.
    let punch_a = authorized_ws_punch(&mut web_a, registered, operator, license, "A").await?;
    let punch_b = authorized_ws_punch(&mut web_b, registered, operator, license, "B").await?;
    for punch in [&punch_a, &punch_b] {
        assert_eq!(permit(punch, server_key)["kind"], "punch");
        assert_eq!(punch.nat_type.enum_value(), Ok(NatType::SYMMETRIC));
        assert_eq!(
            AddrMangle::decode(&punch.socket_addr).ip().to_string(),
            WEB_IP
        );
    }
    assert_ne!(
        AddrMangle::decode(&punch_a.socket_addr).port(),
        AddrMangle::decode(&punch_b.socket_addr).port(),
        "simultaneous web controllers must not share a rendezvous address"
    );
    let session = permit(&punch_a, server_key)["id"].clone();

    // The controlled device answers with its signed relay-link proof; the
    // reply must reach the matching web controller only.
    let relay_id = uuid::Uuid::new_v4().to_string();
    let mut target = secured(server_key, RENDEZVOUS).await?;
    let mut packet = RendezvousMessage::new();
    let mut reply = RelayResponse {
        socket_addr: punch_a.socket_addr.clone(),
        uuid: relay_id.clone(),
        relay_server: punch_a.relay_server.clone(),
        ..Default::default()
    };
    reply.mut_unknown_fields().add_length_delimited(
        FIELD,
        serde_json::to_vec(&signed(
            device,
            "relay-link",
            json!({"session_id":session,"uuid":relay_id,"relay_host":"hbbr"}),
        ))?,
    );
    packet.set_relay_response(reply);
    target.send(&packet).await?;
    let relay_response = tokio::select! {
        response = ws_read(&mut web_a) => response.map_err(|error| {
            hbb_common::anyhow::anyhow!(
                "web controller A did not receive the relay response: {error:#}"
            )
        })?,
        response = ws_read_next(&mut web_b) => {
            let response = response.map_err(|error| {
                hbb_common::anyhow::anyhow!(
                    "web controller B read failed while controller A awaited its relay response: {error:#}"
                )
            })?;
            hbb_common::bail!(
                "web controller B received an unexpected message while controller A awaited its relay response: {response:?}"
            );
        }
    };
    let relay_response = match relay_response.union {
        Some(Union::RelayResponse(relay_response)) => relay_response,
        other => {
            hbb_common::bail!(
                "web controller A received an unexpected rendezvous message: {other:?}"
            );
        }
    };
    assert_eq!(relay_response.uuid, relay_id);
    // Observe B for one normal response window after A receives the reply.
    let unexpected = ws_try_read(&mut web_b, WS_READ_TIMEOUT)
        .await
        .map_err(|error| {
            hbb_common::anyhow::anyhow!(
                "web controller B read failed during relay response isolation check: {error:#}"
            )
        })?;
    assert!(
        unexpected.is_none(),
        "web controller B received an unexpected rendezvous message: {unexpected:?}"
    );
    assert!(matches!(
        read(&mut target).await?.union,
        Some(Union::RelayResponse(_))
    ));

    // Relay pairing: the web leg is admitted by its proxied real IP, the
    // controlled leg by its registered IP, and data flows both ways.
    let mut web_relay =
        ws_connect("ws://hbbr:21119/ws/relay", Some(WS_SECRET), "https", WEB_IP).await?;
    packet.set_request_relay(RequestRelay {
        uuid: relay_id.clone(),
        licence_key: license.to_owned(),
        ..Default::default()
    });
    ws_send(&mut web_relay, &packet).await?;
    let mut target_relay = connect("hbbr:21117").await?;
    target_relay.send(&packet).await?;
    web_relay
        .send(tungstenite::Message::Binary(
            b"web controller data".to_vec(),
        ))
        .await?;
    assert_eq!(
        target_relay.next_timeout(8_000).await.unwrap()?.as_ref(),
        b"web controller data"
    );
    target_relay.send_raw(b"target data".to_vec()).await?;
    let echoed = tokio::time::timeout(Duration::from_secs(8), web_relay.next())
        .await?
        .ok_or_else(|| hbb_common::anyhow::anyhow!("relay websocket closed"))??;
    assert_eq!(
        echoed,
        tungstenite::Message::Binary(b"target data".to_vec())
    );

    // A relay uuid that was never authorized is refused at hbbr even with
    // a verified proxy handshake.
    let mut rogue =
        ws_connect("ws://hbbr:21119/ws/relay", Some(WS_SECRET), "https", WEB_IP).await?;
    packet.set_request_relay(RequestRelay {
        uuid: uuid::Uuid::new_v4().to_string(),
        licence_key: license.to_owned(),
        ..Default::default()
    });
    ws_send(&mut rogue, &packet).await?;
    let refused = tokio::time::timeout(Duration::from_secs(8), rogue.next()).await?;
    assert!(
        !matches!(refused, Some(Ok(tungstenite::Message::Binary(_)))),
        "unauthorized relay uuid must not pair"
    );
    println!("managed websocket authorization, relay pairing and spoof rejection passed");
    Ok(())
}

async fn post(
    http: &reqwest::Client,
    route: &str,
    token: Option<&str>,
    data: Value,
) -> ResultType<Value> {
    let mut request = http.post(format!("{API}{route}")).json(&data);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let response = request.send().await?;
    let status = response.status();
    let text = response.text().await?;
    if !status.is_success() {
        hbb_common::bail!("{route} returned {status}: {text}");
    }
    Ok(if text.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&text)?
    })
}

#[tokio::main]
async fn main() -> ResultType<()> {
    sodiumoxide::init().unwrap();
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()?;
    let license = std::fs::read_to_string("/fixtures/id_ed25519.pub")?;
    let server_key = sign::PublicKey::from_slice(&base64::decode(&license)?).unwrap();
    let (public, device) = sign::gen_keypair();
    let login = post(
        &http,
        "/api/login",
        None,
        json!({"username":"admin","password":"wire-admin-password"}),
    )
    .await?;
    let operator = login["access_token"].as_str().unwrap();
    let enroll = post(
        &http,
        "/api/admin/device-enrollment",
        Some(operator),
        json!({"device_id":TARGET}),
    )
    .await?;
    let machine = b"managed-wire-fixture";
    let uuid = base64::encode(machine);
    let enrolled = post(
        &http,
        "/api/devices/deploy",
        enroll["token"].as_str(),
        json!({"id":TARGET,"uuid":uuid,"pk":base64::encode(public.0)}),
    )
    .await?;
    assert_eq!(enrolled["result"], "OK");

    let udp = UdpSocket::bind("0.0.0.0:0").await?;
    udp.connect(RENDEZVOUS).await?;
    let mut packet = RendezvousMessage::new();
    let mut registration = RegisterPk {
        id: TARGET.to_owned(),
        pk: public.0.to_vec().into(),
        uuid: machine.to_vec().into(),
        ..Default::default()
    };
    registration.mut_unknown_fields().add_length_delimited(
        FIELD,
        serde_json::to_vec(&signed(&device, "register", json!({"uuid":uuid})))?,
    );
    packet.set_register_pk(registration);
    udp.send(&packet.write_to_bytes()?).await?;
    let _ = udp_reply(&udp).await?;
    assert_eq!(
        udp_reply(&udp).await?.register_pk_response().result.value(),
        0
    );
    println!("enrollment and signed UDP registration passed");
    check_websocket(&http, &server_key, &device, &udp, operator, &license).await?;
    // Refresh the registration window for the native flows below.
    let mut registration = RegisterPk {
        id: TARGET.to_owned(),
        pk: public.0.to_vec().into(),
        uuid: machine.to_vec().into(),
        ..Default::default()
    };
    registration.mut_unknown_fields().add_length_delimited(
        FIELD,
        serde_json::to_vec(&signed(&device, "register", json!({"uuid":uuid})))?,
    );
    packet.set_register_pk(registration);
    udp.send(&packet.write_to_bytes()?).await?;
    let _ = udp_reply(&udp).await?;
    assert_eq!(
        udp_reply(&udp).await?.register_pk_response().result.value(),
        0
    );

    let mut controller = secured(&server_key, RENDEZVOUS).await?;
    packet.set_punch_hole_request(PunchHoleRequest {
        id: TARGET.to_owned(),
        token: operator.to_owned(),
        licence_key: license.clone(),
        ..Default::default()
    });
    controller.send(&packet).await?;
    let udp_packet = udp_reply(&udp).await?;
    let local: &FetchLocalAddr = udp_packet.fetch_local_addr();
    let local_permit = permit(local, &server_key);
    assert_eq!(local_permit["target"], TARGET);
    assert_eq!(local_permit["kind"], "intranet");
    assert_eq!(local_permit["relay_host"], "hbbr");
    println!("official-style key exchange and signed P2P permit passed");
    check_direct_tcp(&server_key, &udp, operator, &license).await?;
    println!("non-LAN rendezvous negotiation and two-address TCP transfer passed");

    let relay_id = uuid::Uuid::new_v4().to_string();
    let mut controller = secured(&server_key, RENDEZVOUS).await?;
    packet.set_request_relay(RequestRelay {
        id: TARGET.to_owned(),
        token: operator.to_owned(),
        uuid: relay_id.clone(),
        relay_server: "hbbr".to_owned(),
        ..Default::default()
    });
    controller.send(&packet).await?;
    let udp_packet = udp_reply(&udp).await?;
    let relay_request = udp_packet.request_relay();
    let relay_permit = permit(relay_request, &server_key);
    assert_eq!(relay_permit["relay_uuid"], relay_id);

    let mut target = secured(&server_key, RENDEZVOUS).await?;
    let mut reply = RelayResponse {
        socket_addr: relay_request.socket_addr.clone(),
        ..Default::default()
    };
    reply.mut_unknown_fields().add_length_delimited(
        FIELD,
        serde_json::to_vec(&signed(
            &device,
            "relay-link",
            json!({"session_id":relay_permit["id"],"uuid":relay_id,"relay_host":"hbbr"}),
        ))?,
    );
    packet.set_relay_response(reply);
    target.send(&packet).await?;
    assert!(matches!(
        read(&mut controller).await?.union,
        Some(Union::RelayResponse(_))
    ));
    assert!(matches!(
        read(&mut target).await?.union,
        Some(Union::RelayResponse(_))
    ));

    packet.set_request_relay(RequestRelay {
        uuid: relay_id,
        licence_key: license,
        ..Default::default()
    });
    let mut a = connect("hbbr:21117").await?;
    let mut b = connect("hbbr:21117").await?;
    a.send(&packet).await?;
    b.send(&packet).await?;
    a.set_raw();
    b.set_raw();
    a.send_raw(b"managed relay fixture".to_vec()).await?;
    let bytes = b
        .next_timeout(8_000)
        .await
        .ok_or_else(|| hbb_common::anyhow::anyhow!("relay data timed out"))??;
    assert_eq!(bytes.as_ref(), b"managed relay fixture");
    println!("signed relay acknowledgment and hbbr forwarding passed");

    let session = &relay_permit["id"];
    post(&http, "/api/managed/event", None, signed(&device, "event",
        json!({"id":session,"local_id":37,"state":"authorized","transport":"relay","primary_auth":1}))).await?;
    post(
        &http,
        &format!(
            "/api/admin/sessions/{}/disconnect",
            session.as_str().unwrap()
        ),
        Some(operator),
        json!({}),
    )
    .await?;
    let disconnect = post(
        &http,
        "/api/managed/heartbeat",
        None,
        signed(
            &device,
            "heartbeat",
            json!({"sessions":[{"id":session,"local_id":37}]}),
        ),
    )
    .await?;
    assert_eq!(disconnect["disconnect"], json!([37]));
    println!("relay session activation and disconnect delivery passed");
    Ok(())
}
