//! Полный сценарий: A приглашает B, они переписываются; плюс попытки всё сломать.

use opal_core::{CoreError, Identity, Invite, Role};

const NOW: u64 = 1_800_000_000;
const DAY: u64 = 24 * 60 * 60;

fn relays() -> Vec<String> {
    vec!["wss://relay.one.example".into(), "wss://relay.two.example".into()]
}

/// A создаёт приглашение, передаёт его текстом (как через QR), B принимает, A завершает.
fn handshake() -> (Identity, Identity, opal_core::Conversation, opal_core::Conversation) {
    let mut alice = Identity::generate();
    let bob = Identity::generate();

    let (invite, pending) = alice.create_invite(relays(), NOW, DAY).unwrap();
    let shown = invite.to_link().unwrap();
    let scanned = Invite::parse(&shown).unwrap();

    let (bob_conv, first) = bob.accept_invite(&scanned, b"privet, eto Bob", NOW + 60).unwrap();
    assert!(pending.listening_addresses(NOW + 60).contains(&first.address), "A должна слушать адрес первого пакета");

    let (alice_conv, text) = alice.complete_invite(&pending, &first.body, NOW + 120).unwrap();
    assert_eq!(text, b"privet, eto Bob");
    (alice, bob, alice_conv, bob_conv)
}

#[test]
fn full_conversation_both_ways() {
    let (alice, bob, mut a, mut b) = handshake();
    assert_eq!(a.role(), Role::Inviter);
    assert_eq!(b.role(), Role::Invitee);
    assert_eq!(a.peer_identity(), bob.identity_key());
    assert_eq!(b.peer_identity(), alice.identity_key());

    for i in 0..5 {
        let p = a.encrypt(format!("A->B {i}").as_bytes(), NOW + 200 + i).unwrap();
        assert!(b.listening_addresses(NOW + 200 + i).contains(&p.address));
        assert_eq!(b.decrypt(&p.body).unwrap(), format!("A->B {i}").as_bytes());

        let p = b.encrypt(format!("B->A {i}").as_bytes(), NOW + 300 + i).unwrap();
        assert!(a.listening_addresses(NOW + 300 + i).contains(&p.address));
        assert_eq!(a.decrypt(&p.body).unwrap(), format!("B->A {i}").as_bytes());
    }
}

#[test]
fn out_of_order_delivery_works() {
    let (_, _, mut a, mut b) = handshake();
    let p1 = a.encrypt(b"one", NOW + 200).unwrap();
    let p2 = a.encrypt(b"two", NOW + 201).unwrap();
    let p3 = a.encrypt(b"three", NOW + 202).unwrap();
    // Релеи не обещают порядок.
    assert_eq!(b.decrypt(&p3.body).unwrap(), b"three");
    assert_eq!(b.decrypt(&p1.body).unwrap(), b"one");
    assert_eq!(b.decrypt(&p2.body).unwrap(), b"two");
}

#[test]
fn addresses_leave_the_invite_after_handshake() {
    let mut alice = Identity::generate();
    let bob = Identity::generate();
    let (invite, pending) = alice.create_invite(relays(), NOW, DAY).unwrap();
    let (mut b, first) = bob.accept_invite(&invite, b"hi", NOW).unwrap();
    let (mut a, _) = alice.complete_invite(&pending, &first.body, NOW).unwrap();

    let invite_addrs = pending.listening_addresses(NOW);
    let pa = a.encrypt(b"x", NOW).unwrap();
    let pb = b.encrypt(b"y", NOW).unwrap();
    assert!(!invite_addrs.contains(&pa.address));
    assert!(!invite_addrs.contains(&pb.address));
    assert_ne!(pa.address, pb.address, "у направлений разные адреса");
}

#[test]
fn addresses_rotate_daily() {
    let (_, _, mut a, _) = handshake();
    let today = a.encrypt(b"x", NOW + 200).unwrap();
    let tomorrow = a.encrypt(b"x", NOW + 200 + DAY).unwrap();
    assert_ne!(today.address, tomorrow.address);
}

#[test]
fn packets_hide_message_length() {
    let (_, _, mut a, _) = handshake();
    let short = a.encrypt(b"da", NOW + 200).unwrap();
    let long = a.encrypt(&[b'a'; 900], NOW + 201).unwrap();
    assert_eq!(short.body.len(), long.body.len());
}

#[test]
fn invite_works_only_once() {
    let mut alice = Identity::generate();
    let (invite, pending) = alice.create_invite(relays(), NOW, DAY).unwrap();

    let (_, first) = Identity::generate().accept_invite(&invite, b"I am Bob", NOW).unwrap();
    alice.complete_invite(&pending, &first.body, NOW).unwrap();

    // Кто-то подсмотрел приглашение и пытается ответить вторым.
    let (_, second) = Identity::generate().accept_invite(&invite, b"I am also Bob", NOW).unwrap();
    assert!(matches!(alice.complete_invite(&pending, &second.body, NOW), Err(CoreError::SessionCreation)));
}

#[test]
fn expired_invite_is_rejected() {
    let mut alice = Identity::generate();
    let (invite, pending) = alice.create_invite(relays(), NOW, DAY).unwrap();
    let bob = Identity::generate();
    assert!(matches!(bob.accept_invite(&invite, b"late", NOW + DAY), Err(CoreError::InviteExpired)));

    let (_, first) = bob.accept_invite(&invite, b"just in time", NOW + DAY - 1).unwrap();
    assert!(matches!(alice.complete_invite(&pending, &first.body, NOW + DAY + 1), Err(CoreError::InviteExpired)));
}

#[test]
fn tampered_packet_is_rejected() {
    let (_, _, mut a, mut b) = handshake();
    let mut p = a.encrypt(b"secret", NOW + 200).unwrap();
    let last = p.body.len() - 1;
    p.body[last] ^= 1;
    assert!(b.decrypt(&p.body).is_err());
    assert!(b.decrypt(&[]).is_err());
    assert!(b.decrypt(&[0, 1, 2, 3]).is_err());
}

#[test]
fn identity_survives_save_and_load() {
    let mut alice = Identity::generate();
    let key = [42u8; 32];
    let (invite, pending) = alice.create_invite(relays(), NOW, DAY).unwrap();
    let saved = alice.to_encrypted(&key);
    drop(alice);

    let mut alice = Identity::from_encrypted(&saved, &key).unwrap();
    let (_, first) = Identity::generate().accept_invite(&invite, b"after restart", NOW).unwrap();
    let (_, text) = alice.complete_invite(&pending, &first.body, NOW).unwrap();
    assert_eq!(text, b"after restart");

    assert!(matches!(Identity::from_encrypted(&saved, &[0u8; 32]), Err(CoreError::Storage)));
}

#[test]
fn conversations_survive_save_and_restore() {
    // Как при перезапуске приложения: всё сохранено, загружено обратно, переписка продолжается.
    let key = [42u8; 32];
    let storage = [7u8; 32];
    let mut alice = Identity::generate();
    let bob = Identity::generate();
    let (invite, pending) = alice.create_invite(relays(), NOW, DAY).unwrap();

    // A сохранила личность и ожидающее приглашение, «перезапустилась».
    let saved_identity = alice.to_encrypted(&storage);
    let saved_pending = pending.export();
    drop((alice, pending));
    let mut alice = Identity::from_encrypted(&saved_identity, &storage).unwrap();
    let pending = opal_core::PendingInvite::import(&saved_pending).unwrap();

    let (b_conv, first) = bob.accept_invite(&invite, b"hi", NOW).unwrap();
    let (a_conv, _) = alice.complete_invite(&pending, &first.body, NOW).unwrap();

    let a_saved = a_conv.export(&key);
    let b_saved = b_conv.export(&key);
    drop((a_conv, b_conv));
    let mut a_conv = opal_core::Conversation::import(&a_saved, &key).unwrap();
    let mut b_conv = opal_core::Conversation::import(&b_saved, &key).unwrap();
    assert_eq!(a_conv.role(), Role::Inviter);
    assert_eq!(a_conv.peer_identity(), bob.identity_key());
    // Адреса после загрузки те же: собеседник по-прежнему нас найдёт.
    let p = b_conv.encrypt(b"x", NOW).unwrap();
    assert!(a_conv.listening_addresses(NOW).contains(&p.address));
    assert_eq!(a_conv.decrypt(&p.body).unwrap(), b"x");

    let p = a_conv.encrypt(b"after restart", NOW).unwrap();
    assert_eq!(b_conv.decrypt(&p.body).unwrap(), b"after restart");

    // Чужой ключ или испорченные данные — ошибка, а не паника.
    assert!(matches!(opal_core::Conversation::import(&a_saved, &[0u8; 32]), Err(CoreError::Storage)));
    assert!(matches!(opal_core::Conversation::import(&a_saved[..10], &key), Err(CoreError::Storage)));
    assert!(matches!(opal_core::PendingInvite::import(&[9u8; 41]), Err(CoreError::Storage)));
}
