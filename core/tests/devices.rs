//! Несколько устройств: привязка, сессия по запасному ключу, одно событие на всех.

use opal_core::device::{self, MULTI};
use opal_core::{Identity, Invite, Role};

const NOW: u64 = 1_800_000_000;

fn relays() -> Vec<String> {
    vec!["wss://relay.one.example".into()]
}

#[test]
fn link_then_contact_talks_to_both_devices() {
    // Алиса-телефон (главное) и Боб давно знакомы.
    let mut phone = Identity::generate();
    let bob = Identity::generate();
    let (invite, pending) = phone.create_invite(relays(), NOW, 3600).unwrap();
    let (mut bob_phone, first) = bob.accept_invite(&invite, b"hi", NOW).unwrap();
    let (mut phone_bob, _) = phone.complete_invite(&pending, &first.body, NOW).unwrap();

    // Ноутбук Алисы показывает ссылку привязки; принять её как контакт нельзя.
    let mut laptop = Identity::generate();
    let (link, link_pending) = laptop.create_device_link(relays(), NOW).unwrap();
    let text = link.to_device_link().unwrap();
    assert!(text.starts_with("opal://link#opald1"));
    assert!(Invite::parse(&text).is_err(), "ссылка привязки — не приглашение");
    assert!(Invite::parse_device_link(&invite.to_link().unwrap()).is_err());
    let scanned = Invite::parse_device_link(&text).unwrap();
    assert!(scanned.expires_at <= NOW + device::LINK_TTL_SECS);

    // Телефон принимает привязку; обе стороны переходят на «свой» адрес.
    let own = [42u8; 32];
    let (mut phone_laptop, hello) = phone.accept_invite(&scanned, b"link", NOW).unwrap();
    let (mut laptop_phone, got) = laptop.complete_invite(&link_pending, &hello.body, NOW).unwrap();
    assert_eq!(got, b"link");
    phone_laptop.set_addresses(own, Role::Own);
    laptop_phone.set_addresses(own, Role::Own);
    let p = laptop_phone.encrypt(b"sync", NOW).unwrap();
    assert!(phone_laptop.listening_addresses(NOW).contains(&p.address), "свой адрес общий");
    assert_eq!(phone_laptop.decrypt(&p.body).unwrap(), b"sync");

    // Телефон рассказывает Бобу про ноутбук; Боб открывает сессию по запасному ключу.
    let fallback = laptop.new_fallback_key().unwrap();
    let pair = *bob_phone.address_secret();
    assert_eq!(pair, *phone_bob.address_secret(), "секрет пары у обоих один");
    let mut bob_laptop = bob.session_to_device(laptop.identity_key(), fallback, pair, bob_phone.role()).unwrap();
    // Ноутбук знает секрет пары от телефона и слушает те же адреса.
    let hello = bob_laptop.encrypt(b"privet, noutbuk", NOW).unwrap();
    assert!(phone_bob.listening_addresses(NOW).contains(&hello.address));
    let (mut laptop_bob, text) = laptop.session_from_device(&hello.body, pair, phone_bob.role()).unwrap();
    assert_eq!(text, b"privet, noutbuk");
    assert_eq!(laptop_bob.peer_identity(), bob.identity_key());

    // Боб пишет одно событие на оба устройства Алисы.
    let (tp, tl) = (bob_phone.tag(&phone.identity_key(), NOW), bob_phone.tag(&laptop.identity_key(), NOW));
    let (key, content) = device::seal_content(b"oboim").unwrap();
    let body = device::pack(
        bob_phone.tag(&bob.identity_key(), NOW),
        &[(tp, bob_phone.encrypt_body(key.as_ref()).unwrap()), (tl, bob_laptop.encrypt_body(key.as_ref()).unwrap())],
        &content,
    )
    .unwrap();
    assert_eq!(body[0], MULTI);
    let m = device::unpack(&body).unwrap();
    assert_eq!(m.sender, phone_bob.tag(&bob.identity_key(), NOW), "по метке видно, чья сессия");
    let mine = phone_bob.tags(&phone.identity_key(), NOW);
    let k = phone_bob.decrypt(m.copy_for(&mine).unwrap()).unwrap();
    assert_eq!(m.open(&k).unwrap(), b"oboim");
    let mine = laptop_bob.tags(&laptop.identity_key(), NOW);
    let k = laptop_bob.decrypt(m.copy_for(&mine).unwrap()).unwrap();
    assert_eq!(m.open(&k).unwrap(), b"oboim");

    // Ноутбук отвечает Бобу своей сессией (уже не PreKey-путь у Боба).
    let r = laptop_bob.encrypt(b"otvet s noutbuka", NOW).unwrap();
    assert!(bob_phone.listening_addresses(NOW).contains(&r.address));
    assert_eq!(bob_laptop.decrypt(&r.body).unwrap(), b"otvet s noutbuka");
    assert!(bob_phone.decrypt(&r.body).is_err(), "чужая сессия не читает");
    // Неудачная попытка не сломала сессию телефона.
    let again = phone_bob.encrypt(b"vsyo eshchyo rabotaet", NOW).unwrap();
    assert_eq!(bob_phone.decrypt(&again.body).unwrap(), b"vsyo eshchyo rabotaet");

    // Отвязка: пара переезжает на новый секрет, сессии остаются.
    let fresh = [7u8; 32];
    phone_bob.set_addresses(fresh, phone_bob.role());
    bob_phone.set_addresses(fresh, bob_phone.role());
    let moved = phone_bob.encrypt(b"novyi adres", NOW).unwrap();
    assert!(!laptop_bob.listening_addresses(NOW).contains(&moved.address), "отвязанный новых адресов не знает");
    assert_eq!(bob_phone.decrypt(&moved.body).unwrap(), b"novyi adres");

    // Сессии переживают сохранение вместе с ролью «свои».
    let key = [9u8; 32];
    let restored = opal_core::Conversation::import(&phone_laptop.export(&key), &key).unwrap();
    assert_eq!(restored.role(), Role::Own);
}
