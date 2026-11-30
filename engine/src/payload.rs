//! Что лежит внутри зашифрованного сообщения: `[тип: u8][данные]`.
//!
//! Тип нужен с первого дня, чтобы добавлять новое, не ломая старые версии:
//! незнакомый тип старая версия просто пропустит.

const TEXT: u8 = 0x01;
/// Текст, который исчезнет: `[0x02][секунды: u32 BE][текст]`.
const TEXT_TTL: u8 = 0x02;
/// Собеседник сменил таймер исчезающих сообщений: `[0x03][секунды: u32 BE]` (0 — выключил).
const TIMER: u8 = 0x03;
/// Фото или видео: `[0x04][срок: u32][id: 16][ключ: 32][вид: u8][размер: u32][ширина: u32]
/// [высота: u32][длительность, мс: u32][длина миниатюры: u32][миниатюра][подпись]`.
/// Сам файл идёт отдельными пакетами-частями (media.rs), зашифрованными этим ключом.
const MEDIA: u8 = 0x04;
/// «Удалить у всех»: `[0x05][событие сообщения: 32][есть файл: u8][id файла: 16]`.
/// Собеседник стирает своё сообщение с этим событием (и файл, если он ещё в пути).
const DELETE: u8 = 0x05;
/// «Пришли части заново»: `[0x06][id файла: 16][сколько: u16][номера: u32…]`.
/// Части уходят на один релей; если релей её потерял, получатель просит её снова.
const RESEND: u8 = 0x06;
/// Больше номеров в одной просьбе не бывает.
pub(crate) const MAX_RESEND: usize = 1024;
/// «Теперь я читаю здесь»: `[0x07][сколько: u8]([длина: u8][адрес wss://…])…`.
/// Собеседник пишет на эти релеи. Старые версии тип не знают и пишут по-старому.
const RELAYS: u8 = 0x07;
/// Больше релеев у пары не бывает.
pub(crate) const MAX_RELAYS: usize = 5;
/// Пустышка для маскировки: `[0x08][что угодно]`. Получатель молча отбрасывает
/// (старые версии — тоже, как незнакомый тип). Снаружи не отличить от сообщения.
const COVER: u8 = 0x08;
/// «Мне помогают эти мосты»: `[0x09][сколько: u8]([длина: u16 BE][строка моста])…`.
/// Только публичные мосты (от Tor Project или от других контактов), которыми
/// отправитель сейчас реально подключён. Проверяет и хранит их движок.
const BRIDGES: u8 = 0x09;
/// Ответ на сообщение: `[0x0A][срок: u32][событие: 32][оно моё: u8][длина цитаты: u16][цитата][текст]`.
/// «Моё» — с точки зрения отправителя ответа.
const REPLY: u8 = 0x0A;
/// «Я поправил своё сообщение»: `[0x0B][событие: 32][новый текст]`.
const EDIT: u8 = 0x0B;
/// Реакция на сообщение: `[0x0F][событие: 32][эмодзи]`; без эмодзи — убрать.
/// (`0x0E` — служебное об устройствах, device.rs.)
const REACT: u8 = 0x0F;
/// Какие реакции бывают. Другие (и любой текст вместо них) отбрасываются.
pub const REACTIONS: [&str; 8] = ["👍", "❤️", "😂", "😮", "😢", "🙏", "🔥", "👎"];
/// Файл с именем: `[0x0C][срок: u32][id: 16][ключ: 32][размер: u32][длина имени: u16][имя][подпись]`.
/// Части — как у фото и видео (media.rs).
const FILE: u8 = 0x0C;
/// Цитата в ответе — не длиннее (байт).
/// Группа: приглашение, ответ на него, выход, состав. Только по переписке пары
/// (Olm): так создатель группы подтверждён тем же, кем подтверждён контакт.
/// `[тип][вид u8][группа: 16]…`
const GROUP: u8 = 0x0D;
const G_INVITE: u8 = 1;
const G_JOIN: u8 = 2;
const G_LEAVE: u8 = 3;
const G_STATE: u8 = 4;
const G_REMOVED: u8 = 5;
/// Участник — создателю: ключи всех моих устройств (новое устройство или отвязка).
const G_KEYS: u8 = 6;
/// Больше участников состав не вместит в одно сообщение (ключ ~230 байт).
pub(crate) const MAX_MEMBERS: usize = 50;
/// Записей в составе: у человека может быть несколько устройств — у каждого свой ключ.
pub(crate) const MAX_ENTRIES: usize = 100;
pub(crate) const MAX_NICK: usize = 64;
pub(crate) const MAX_GROUP_NAME: usize = 100;
const MAX_GROUP_KEY: usize = 400;
pub(crate) const MAX_QUOTE: usize = 200;
/// Имя файла — не длиннее (байт).
pub(crate) const MAX_FILE_NAME: usize = 200;
/// Больше мостов в одном сообщении не бывает.
pub(crate) const MAX_SHARED_BRIDGES: usize = 3;
/// Длиннее строки моста не бывает (у WebTunnel — пара сотен знаков).
const MAX_BRIDGE_LINE: usize = 1000;

use opal_store::{MediaInfo, MediaKind};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Payload {
    /// Текст; `ttl` — через сколько секунд после получения стереть (0 — не стирать).
    Text { text: String, ttl: u32 },
    Timer(u32),
    Media { info: MediaInfo, caption: String, ttl: u32 },
    Delete { event: [u8; 32], media: Option<[u8; 16]> },
    Resend { media: [u8; 16], parts: Vec<u32> },
    /// Где собеседник теперь читает.
    Relays(Vec<String>),
    /// Маскировочная пустышка.
    Cover,
    /// Мосты Tor, которые помогают собеседнику (строки ещё не проверены).
    Bridges(Vec<String>),
    /// Ответ на сообщение `event`; `mine` — оно было отправителя ответа.
    Reply { text: String, ttl: u32, event: [u8; 32], mine: bool, quote: String },
    /// Собеседник поправил своё сообщение.
    Edit { event: [u8; 32], text: String },
    /// Реакция на сообщение `event` (пустая — убрать).
    React { event: [u8; 32], emoji: String },
    /// Меня зовут в группу.
    GroupInvite { group: [u8; 16], name: String },
    /// Позванный согласен: его имя в группе и ключ его сессии отправителя.
    GroupJoin { group: [u8; 16], nick: String, key: Vec<u8> },
    /// Позванный отказался или участник вышел.
    GroupLeave { group: [u8; 16] },
    /// Новый состав от создателя.
    GroupState(Box<GroupState>),
    /// Создатель убрал меня (или распустил группу).
    GroupRemoved { group: [u8; 16], version: u32 },
    /// Ключи всех устройств участника (создателю).
    GroupKeys { group: [u8; 16], keys: Vec<Vec<u8>> },
    /// Тип из будущей версии Опала.
    Unknown(u8),
}

/// Состав группы, как его раздаёт создатель.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GroupState {
    pub group: [u8; 16],
    pub version: u32,
    pub secret: [u8; 32],
    pub timer: u32,
    pub name: String,
    pub relays: Vec<String>,
    pub members: Vec<GroupMember>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GroupMember {
    pub identity: [u8; 32],
    pub nick: String,
    pub key: Vec<u8>,
}

fn put16(out: &mut Vec<u8>, data: &[u8]) {
    out.extend_from_slice(&(data.len() as u16).to_be_bytes());
    out.extend_from_slice(data);
}

fn get16(data: &[u8], max: usize) -> Option<(&[u8], &[u8])> {
    let (len, rest) = data.split_at_checked(2)?;
    let len = usize::from(u16::from_be_bytes([len[0], len[1]]));
    if len > max {
        return None;
    }
    rest.split_at_checked(len)
}

fn get_str(data: &[u8], max: usize) -> Option<(String, &[u8])> {
    let (s, rest) = get16(data, max)?;
    Some((std::str::from_utf8(s).ok()?.to_string(), rest))
}

fn group_head(kind: u8, group: &[u8; 16]) -> Vec<u8> {
    let mut out = vec![GROUP, kind];
    out.extend_from_slice(group);
    out
}

pub(crate) fn group_invite(group: &[u8; 16], name: &str) -> Vec<u8> {
    let mut out = group_head(G_INVITE, group);
    put16(&mut out, clip(name, MAX_GROUP_NAME).as_bytes());
    out
}

pub(crate) fn group_join(group: &[u8; 16], nick: &str, key: &[u8]) -> Vec<u8> {
    let mut out = group_head(G_JOIN, group);
    put16(&mut out, clip(nick, MAX_NICK).as_bytes());
    put16(&mut out, key);
    out
}

pub(crate) fn group_keys(group: &[u8; 16], keys: &[Vec<u8>]) -> Vec<u8> {
    let mut out = group_head(G_KEYS, group);
    let keys: Vec<&Vec<u8>> = keys.iter().take(opal_core::device::MAX_DEVICES).collect();
    out.push(keys.len() as u8);
    for k in keys {
        put16(&mut out, k);
    }
    out
}

pub(crate) fn group_leave(group: &[u8; 16]) -> Vec<u8> {
    group_head(G_LEAVE, group)
}

pub(crate) fn group_removed(group: &[u8; 16], version: u32) -> Vec<u8> {
    let mut out = group_head(G_REMOVED, group);
    out.extend_from_slice(&version.to_be_bytes());
    out
}

pub(crate) fn group_state(s: &GroupState) -> Vec<u8> {
    let mut out = group_head(G_STATE, &s.group);
    out.extend_from_slice(&s.version.to_be_bytes());
    out.extend_from_slice(&s.secret);
    out.extend_from_slice(&s.timer.to_be_bytes());
    put16(&mut out, clip(&s.name, MAX_GROUP_NAME).as_bytes());
    let relays: Vec<&String> = s.relays.iter().filter(|r| valid_relay(r)).take(MAX_RELAYS).collect();
    out.push(relays.len() as u8);
    for r in relays {
        put16(&mut out, r.as_bytes());
    }
    let members: Vec<&GroupMember> = s.members.iter().take(MAX_ENTRIES).collect();
    out.push(members.len() as u8);
    for m in members {
        out.extend_from_slice(&m.identity);
        put16(&mut out, clip(&m.nick, MAX_NICK).as_bytes());
        put16(&mut out, &m.key);
    }
    out
}

fn decode_group(rest: &[u8]) -> Option<Payload> {
    let (&kind, rest) = rest.split_first()?;
    let (group, rest) = take::<16>(rest)?;
    let payload = match kind {
        G_INVITE => {
            let (name, rest) = get_str(rest, MAX_GROUP_NAME)?;
            rest.is_empty().then_some(Payload::GroupInvite { group, name })?
        }
        G_JOIN => {
            let (nick, rest) = get_str(rest, MAX_NICK)?;
            let (key, rest) = get16(rest, MAX_GROUP_KEY)?;
            rest.is_empty().then_some(Payload::GroupJoin { group, nick, key: key.to_vec() })?
        }
        G_LEAVE => rest.is_empty().then_some(Payload::GroupLeave { group })?,
        G_KEYS => {
            let (&n, mut rest) = rest.split_first()?;
            if n == 0 || usize::from(n) > opal_core::device::MAX_DEVICES {
                return None;
            }
            let mut keys = Vec::with_capacity(n.into());
            for _ in 0..n {
                let (k, tail) = get16(rest, MAX_GROUP_KEY)?;
                keys.push(k.to_vec());
                rest = tail;
            }
            rest.is_empty().then_some(Payload::GroupKeys { group, keys })?
        }
        G_REMOVED => {
            let (version, rest) = u32_at(rest)?;
            rest.is_empty().then_some(Payload::GroupRemoved { group, version })?
        }
        G_STATE => {
            let (version, rest) = u32_at(rest)?;
            let (secret, rest) = take::<32>(rest)?;
            let (timer, rest) = u32_at(rest)?;
            let (name, rest) = get_str(rest, MAX_GROUP_NAME)?;
            let (&n, mut rest) = rest.split_first()?;
            if usize::from(n) > MAX_RELAYS {
                return None;
            }
            let mut relays = Vec::new();
            for _ in 0..n {
                let (r, tail) = get_str(rest, 200)?;
                rest = tail;
                if valid_relay(&r) {
                    relays.push(r);
                }
            }
            let (&n, mut rest) = rest.split_first()?;
            if usize::from(n) > MAX_ENTRIES {
                return None;
            }
            let mut members = Vec::with_capacity(n.into());
            for _ in 0..n {
                let (identity, tail) = take::<32>(rest)?;
                let (nick, tail) = get_str(tail, MAX_NICK)?;
                let (key, tail) = get16(tail, MAX_GROUP_KEY)?;
                members.push(GroupMember { identity, nick, key: key.to_vec() });
                rest = tail;
            }
            if !rest.is_empty() {
                return None;
            }
            Payload::GroupState(Box::new(GroupState { group, version, secret, timer, name, relays, members }))
        }
        _ => return None,
    };
    Some(payload)
}

pub(crate) fn text(s: &str) -> Vec<u8> {
    text_ttl(s, 0)
}

/// Текст со сроком жизни. Без срока — обычный тип 0x01 (его понимают и старые версии).
pub(crate) fn text_ttl(s: &str, ttl: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(5 + s.len());
    if ttl == 0 {
        out.push(TEXT);
    } else {
        out.push(TEXT_TTL);
        out.extend_from_slice(&ttl.to_be_bytes());
    }
    out.extend_from_slice(s.as_bytes());
    out
}

pub(crate) fn timer(secs: u32) -> Vec<u8> {
    let mut out = vec![TIMER];
    out.extend_from_slice(&secs.to_be_bytes());
    out
}

/// Обрезает строку не длиннее `max` байт, не разрывая букву.
pub(crate) fn clip(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

pub(crate) fn reply(text: &str, ttl: u32, event: &[u8; 32], mine: bool, quote: &str) -> Vec<u8> {
    let quote = clip(quote, MAX_QUOTE);
    let mut out = Vec::with_capacity(45 + quote.len() + text.len());
    out.push(REPLY);
    out.extend_from_slice(&ttl.to_be_bytes());
    out.extend_from_slice(event);
    out.push(u8::from(mine));
    out.extend_from_slice(&(quote.len() as u16).to_be_bytes());
    out.extend_from_slice(quote.as_bytes());
    out.extend_from_slice(text.as_bytes());
    out
}

pub(crate) fn edit(event: &[u8; 32], text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(33 + text.len());
    out.push(EDIT);
    out.extend_from_slice(event);
    out.extend_from_slice(text.as_bytes());
    out
}

fn decode_reply(rest: &[u8]) -> Option<Payload> {
    let (ttl, rest) = u32_at(rest)?;
    let (event, rest) = take::<32>(rest)?;
    let (&mine, rest) = rest.split_first()?;
    let (len, rest) = rest.split_at_checked(2)?;
    let len = usize::from(u16::from_be_bytes([len[0], len[1]]));
    if len > MAX_QUOTE || mine > 1 {
        return None;
    }
    let (quote, text) = rest.split_at_checked(len)?;
    Some(Payload::Reply {
        text: String::from_utf8_lossy(text).into_owned(),
        ttl,
        event,
        mine: mine == 1,
        quote: String::from_utf8_lossy(quote).into_owned(),
    })
}

pub(crate) fn react(event: &[u8; 32], emoji: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(33 + emoji.len());
    out.push(REACT);
    out.extend_from_slice(event);
    out.extend_from_slice(emoji.as_bytes());
    out
}

fn decode_react(rest: &[u8]) -> Option<Payload> {
    let (event, emoji) = take::<32>(rest)?;
    let emoji = std::str::from_utf8(emoji).ok()?;
    (emoji.is_empty() || REACTIONS.contains(&emoji)).then(|| Payload::React { event, emoji: emoji.to_string() })
}

fn decode_edit(rest: &[u8]) -> Option<Payload> {
    let (event, text) = take::<32>(rest)?;
    if text.is_empty() {
        return None;
    }
    Some(Payload::Edit { event, text: String::from_utf8_lossy(text).into_owned() })
}

fn file(info: &MediaInfo, caption: &str, ttl: u32) -> Vec<u8> {
    let name = clip(&info.name, MAX_FILE_NAME);
    let mut out = Vec::with_capacity(64 + name.len() + caption.len());
    out.push(FILE);
    out.extend_from_slice(&ttl.to_be_bytes());
    out.extend_from_slice(&info.id);
    out.extend_from_slice(&info.key);
    out.extend_from_slice(&info.size.to_be_bytes());
    out.extend_from_slice(&(name.len() as u16).to_be_bytes());
    out.extend_from_slice(name.as_bytes());
    out.extend_from_slice(caption.as_bytes());
    out
}

fn decode_file(rest: &[u8]) -> Option<Payload> {
    let (ttl, rest) = u32_at(rest)?;
    let (id, rest) = take::<16>(rest)?;
    let (key, rest) = take::<32>(rest)?;
    let (size, rest) = u32_at(rest)?;
    let (len, rest) = rest.split_at_checked(2)?;
    let len = usize::from(u16::from_be_bytes([len[0], len[1]]));
    if len == 0 || len > MAX_FILE_NAME || size == 0 || size as usize > crate::MAX_MEDIA {
        return None;
    }
    let (name, caption) = rest.split_at_checked(len)?;
    let info = MediaInfo {
        id,
        key,
        kind: MediaKind::File,
        size,
        width: 0,
        height: 0,
        duration_ms: 0,
        thumb: Vec::new(),
        name: crate::safe_file_name(&String::from_utf8_lossy(name)),
    };
    Some(Payload::Media { info, caption: String::from_utf8_lossy(caption).into_owned(), ttl })
}

pub(crate) fn media(info: &MediaInfo, caption: &str, ttl: u32) -> Vec<u8> {
    if info.kind == MediaKind::File {
        return file(info, caption, ttl);
    }
    let mut out = Vec::with_capacity(128 + info.thumb.len() + caption.len());
    out.push(MEDIA);
    out.extend_from_slice(&ttl.to_be_bytes());
    out.extend_from_slice(&info.id);
    out.extend_from_slice(&info.key);
    out.push(info.kind.code());
    for v in [info.size, info.width, info.height, info.duration_ms, info.thumb.len() as u32] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    out.extend_from_slice(&info.thumb);
    out.extend_from_slice(caption.as_bytes());
    out
}

pub(crate) fn delete(event: &[u8; 32], media: Option<&[u8; 16]>) -> Vec<u8> {
    let mut out = Vec::with_capacity(50);
    out.push(DELETE);
    out.extend_from_slice(event);
    match media {
        Some(id) => {
            out.push(1);
            out.extend_from_slice(id);
        }
        None => out.push(0),
    }
    out
}

pub(crate) fn resend(media: &[u8; 16], parts: &[u32]) -> Vec<u8> {
    let parts = &parts[..parts.len().min(MAX_RESEND)];
    let mut out = Vec::with_capacity(19 + 4 * parts.len());
    out.push(RESEND);
    out.extend_from_slice(media);
    out.extend_from_slice(&(parts.len() as u16).to_be_bytes());
    for p in parts {
        out.extend_from_slice(&p.to_be_bytes());
    }
    out
}

/// Пустышка размером как настоящее сообщение: чаще короткая (как обычный
/// текст), иногда длинная, изредка — как описание фото с миниатюрой.
pub(crate) fn cover(roll: u64) -> Vec<u8> {
    let (min, span) = match roll % 100 {
        0..=79 => (0, 200),
        80..=94 => (200, 2_300),
        _ => (3_000, 9_000),
    };
    let len = min + (roll / 100 % span as u64) as usize;
    let mut out = vec![0u8; 1 + len];
    out[0] = COVER;
    out
}

pub(crate) fn bridges(lines: &[String]) -> Vec<u8> {
    let lines: Vec<&String> =
        lines.iter().filter(|l| !l.is_empty() && l.len() <= MAX_BRIDGE_LINE).take(MAX_SHARED_BRIDGES).collect();
    let mut out = vec![BRIDGES, lines.len() as u8];
    for l in lines {
        out.extend_from_slice(&(l.len() as u16).to_be_bytes());
        out.extend_from_slice(l.as_bytes());
    }
    out
}

fn decode_bridges(rest: &[u8]) -> Option<Payload> {
    let (&n, mut rest) = rest.split_first()?;
    if n == 0 || usize::from(n) > MAX_SHARED_BRIDGES {
        return None;
    }
    let mut lines = Vec::with_capacity(n.into());
    for _ in 0..n {
        let (len, tail) = rest.split_at_checked(2)?;
        let len = usize::from(u16::from_be_bytes([len[0], len[1]]));
        if len == 0 || len > MAX_BRIDGE_LINE {
            return None;
        }
        let (line, tail) = tail.split_at_checked(len)?;
        lines.push(std::str::from_utf8(line).ok()?.to_string());
        rest = tail;
    }
    rest.is_empty().then_some(Payload::Bridges(lines))
}

pub(crate) fn relays(list: &[String]) -> Vec<u8> {
    let list: Vec<&String> = list.iter().filter(|r| valid_relay(r)).take(MAX_RELAYS).collect();
    let mut out = vec![RELAYS, list.len() as u8];
    for r in list {
        out.push(r.len() as u8);
        out.extend_from_slice(r.as_bytes());
    }
    out
}

/// Адрес релея, который можно принять от собеседника: wss://, без пробелов,
/// короткий. ws:// — только для .onion: там шифрует и подтверждает адрес сам Tor.
pub(crate) fn valid_relay(r: &str) -> bool {
    if r.len() > 200 || !r.bytes().all(|b| b.is_ascii_graphic()) {
        return false;
    }
    if let Some(rest) = r.strip_prefix("wss://") {
        return !rest.is_empty();
    }
    r.strip_prefix("ws://").is_some_and(|rest| {
        let host = rest.split(['/', ':']).next().unwrap_or("");
        host.len() > ".onion".len() && host.to_ascii_lowercase().ends_with(".onion")
    })
}

fn decode_relays(rest: &[u8]) -> Option<Payload> {
    let (&n, mut rest) = rest.split_first()?;
    if n == 0 || usize::from(n) > MAX_RELAYS {
        return None;
    }
    let mut list = Vec::with_capacity(n.into());
    for _ in 0..n {
        let (&len, tail) = rest.split_first()?;
        let (url, tail) = tail.split_at_checked(len.into())?;
        let url = std::str::from_utf8(url).ok()?;
        if !valid_relay(url) {
            return None;
        }
        if !list.iter().any(|u| u == url) {
            list.push(url.to_string());
        }
        rest = tail;
    }
    rest.is_empty().then_some(Payload::Relays(list))
}

fn decode_resend(rest: &[u8]) -> Option<Payload> {
    let (media, rest) = take::<16>(rest)?;
    let (n, mut rest) = take::<2>(rest)?;
    let n = u16::from_be_bytes(n) as usize;
    if n > MAX_RESEND || rest.len() != 4 * n {
        return None;
    }
    let mut parts = Vec::with_capacity(n);
    while let Some((p, tail)) = u32_at(rest) {
        parts.push(p);
        rest = tail;
    }
    Some(Payload::Resend { media, parts })
}

fn decode_delete(rest: &[u8]) -> Option<Payload> {
    let (event, rest) = take::<32>(rest)?;
    let (&has, rest) = rest.split_first()?;
    let (media, rest) = match has {
        0 => (None, rest),
        1 => {
            let (id, rest) = take::<16>(rest)?;
            (Some(id), rest)
        }
        _ => return None,
    };
    rest.is_empty().then_some(Payload::Delete { event, media })
}

fn take<const N: usize>(data: &[u8]) -> Option<([u8; N], &[u8])> {
    let (head, rest) = data.split_at_checked(N)?;
    Some((head.try_into().ok()?, rest))
}

fn decode_media(rest: &[u8]) -> Option<Payload> {
    let (ttl, rest) = u32_at(rest)?;
    let (id, rest) = take::<16>(rest)?;
    let (key, rest) = take::<32>(rest)?;
    let (&kind, rest) = rest.split_first()?;
    let kind = MediaKind::from_code(kind)?;
    let (size, rest) = u32_at(rest)?;
    let (width, rest) = u32_at(rest)?;
    let (height, rest) = u32_at(rest)?;
    let (duration_ms, rest) = u32_at(rest)?;
    let (thumb_len, rest) = u32_at(rest)?;
    let (thumb, caption) = rest.split_at_checked(thumb_len as usize)?;
    if size == 0 || size as usize > crate::MAX_MEDIA {
        return None;
    }
    if kind == MediaKind::File {
        return None;
    }
    let info = MediaInfo { id, key, kind, size, width, height, duration_ms, thumb: thumb.to_vec(), name: String::new() };
    Some(Payload::Media { info, caption: String::from_utf8_lossy(caption).into_owned(), ttl })
}

fn u32_at(data: &[u8]) -> Option<(u32, &[u8])> {
    let (head, rest) = data.split_at_checked(4)?;
    Some((u32::from_be_bytes(head.try_into().ok()?), rest))
}

pub(crate) fn decode(data: &[u8]) -> Option<Payload> {
    let (&kind, rest) = data.split_first()?;
    Some(match kind {
        TEXT => Payload::Text { text: String::from_utf8_lossy(rest).into_owned(), ttl: 0 },
        TEXT_TTL => {
            let (ttl, text) = u32_at(rest)?;
            Payload::Text { text: String::from_utf8_lossy(text).into_owned(), ttl }
        }
        TIMER => {
            let (secs, tail) = u32_at(rest)?;
            if !tail.is_empty() {
                return None;
            }
            Payload::Timer(secs)
        }
        MEDIA => decode_media(rest)?,
        DELETE => decode_delete(rest)?,
        RESEND => decode_resend(rest)?,
        RELAYS => decode_relays(rest)?,
        COVER => Payload::Cover,
        BRIDGES => decode_bridges(rest)?,
        REPLY => decode_reply(rest)?,
        EDIT => decode_edit(rest)?,
        REACT => decode_react(rest)?,
        FILE => decode_file(rest)?,
        GROUP => decode_group(rest)?,
        other => Payload::Unknown(other),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_control_roundtrip() {
        let g = [3u8; 16];
        assert_eq!(decode(&group_invite(&g, "Дача")), Some(Payload::GroupInvite { group: g, name: "Дача".into() }));
        assert_eq!(decode(&group_join(&g, "Боб", &[1, 2, 3])), Some(Payload::GroupJoin { group: g, nick: "Боб".into(), key: vec![1, 2, 3] }));
        assert_eq!(decode(&group_leave(&g)), Some(Payload::GroupLeave { group: g }));
        assert_eq!(decode(&group_removed(&g, 7)), Some(Payload::GroupRemoved { group: g, version: 7 }));
        let keys = vec![vec![1u8; 229], vec![2u8; 229]];
        assert_eq!(decode(&group_keys(&g, &keys)), Some(Payload::GroupKeys { group: g, keys }));
        assert_eq!(decode(&group_keys(&g, &[])), None, "без ключей — мусор");
        let state = GroupState {
            group: g,
            version: 2,
            secret: [9; 32],
            timer: 3600,
            name: "Дача".into(),
            relays: vec!["wss://a.example".into(), "http://bad".into()],
            members: (0..MAX_ENTRIES as u8 + 5).map(|i| GroupMember { identity: [i; 32], nick: format!("u{i}"), key: vec![i; 229] }).collect(),
        };
        let bytes = group_state(&state);
        assert!(bytes.len() < 40_000, "состав влезает в одно сообщение: {}", bytes.len());
        // Худший случай: длинные имена, настоящие ключи Megolm, пять длинных релеев —
        // и всё равно одно событие, даже человеку с пятью устройствами.
        let key = opal_core::group::GroupSender::new().session_key().to_vec();
        let worst = GroupState {
            name: "я".repeat(MAX_GROUP_NAME),
            relays: (0..MAX_RELAYS).map(|i| format!("wss://{i}{}", "r".repeat(60))).collect(),
            members: (0..MAX_ENTRIES as u8).map(|i| GroupMember { identity: [i; 32], nick: "ж".repeat(MAX_NICK), key: key.clone() }).collect(),
            ..state.clone()
        };
        let worst = group_state(&worst);
        let shared = opal_core::padding::SHARED_BUCKETS[3] - 4;
        assert!(worst.len() <= shared, "самый большой состав: {} из {shared}", worst.len());
        match decode(&bytes) {
            Some(Payload::GroupState(s)) => {
                assert_eq!(s.members.len(), MAX_ENTRIES);
                assert_eq!(s.relays, vec!["wss://a.example".to_string()]);
                assert_eq!((s.version, s.timer, s.secret, s.name.as_str()), (2, 3600, [9; 32], "Дача"));
            }
            other => panic!("{other:?}"),
        }
        // Обрезанное и с хвостом — мусор.
        assert_eq!(decode(&bytes[..bytes.len() - 1]), None);
        let mut long = group_leave(&g);
        long.push(0);
        assert_eq!(decode(&long), None);
    }

    #[test]
    fn roundtrip() {
        assert_eq!(decode(&text("привет")), Some(Payload::Text { text: "привет".into(), ttl: 0 }));
        assert_eq!(text("a")[0], TEXT);
        assert_eq!(decode(&text_ttl("пока", 3600)), Some(Payload::Text { text: "пока".into(), ttl: 3600 }));
        assert_eq!(decode(&timer(86400)), Some(Payload::Timer(86400)));
        assert_eq!(decode(&timer(0)), Some(Payload::Timer(0)));
        assert_eq!(decode(&[0x7f, 1, 2]), Some(Payload::Unknown(0x7f)));
        assert_eq!(decode(&[TIMER, 1]), None);
        assert_eq!(decode(&delete(&[3; 32], None)), Some(Payload::Delete { event: [3; 32], media: None }));
        assert_eq!(decode(&delete(&[3; 32], Some(&[4; 16]))), Some(Payload::Delete { event: [3; 32], media: Some([4; 16]) }));
        assert_eq!(decode(&delete(&[3; 32], None)[..20]), None);
        assert_eq!(decode(&resend(&[5; 16], &[0, 7, 300])), Some(Payload::Resend { media: [5; 16], parts: vec![0, 7, 300] }));
        assert_eq!(decode(&resend(&[5; 16], &[0, 7])[..22]), None);
        assert_eq!(decode(&[]), None);
    }

    #[test]
    fn reply_edit_file_roundtrip() {
        let long = "ж".repeat(300);
        match decode(&reply("ответ", 60, &[7; 32], true, &long)) {
            Some(Payload::Reply { text, ttl, event, mine, quote }) => {
                assert_eq!((text.as_str(), ttl, event, mine), ("ответ", 60, [7; 32], true));
                assert_eq!(quote.len(), MAX_QUOTE, "цитата обрезана по букве");
                assert!(quote.chars().all(|c| c == 'ж'));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(decode(&edit(&[3; 32], "новое")), Some(Payload::Edit { event: [3; 32], text: "новое".into() }));
        assert_eq!(decode(&edit(&[3; 32], "")), None);
        let info = MediaInfo {
            id: [1; 16],
            key: [2; 32],
            kind: MediaKind::File,
            size: 5000,
            width: 0,
            height: 0,
            duration_ms: 0,
            thumb: Vec::new(),
            name: "отчёт.pdf".into(),
        };
        assert_eq!(decode(&media(&info, "вот", 0)), Some(Payload::Media { info: info.clone(), caption: "вот".into(), ttl: 0 }));
        let evil = MediaInfo { name: "..\\..\\Windows\\evil.exe".into(), ..info };
        match decode(&media(&evil, "", 0)) {
            Some(Payload::Media { info, .. }) => assert_eq!(info.name, "evil.exe", "путь отрезан"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn bridges_roundtrip_and_limits() {
        let lines: Vec<String> = (0..5).map(|i| format!("webtunnel 192.0.2.{i}:443 X url=https://a.example/{i}")).collect();
        assert_eq!(decode(&bridges(&lines)), Some(Payload::Bridges(lines[..MAX_SHARED_BRIDGES].to_vec())));
        assert_eq!(decode(&[BRIDGES, 0]), None, "пустой список не принимается");
        assert_eq!(decode(&bridges(&lines)[..9]), None, "обрезанный");
        let mut long = vec![BRIDGES, 1];
        long.extend_from_slice(&2000u16.to_be_bytes());
        long.extend(std::iter::repeat_n(b'a', 2000));
        assert_eq!(decode(&long), None, "слишком длинная строка");
    }

    #[test]
    fn cover_decodes_and_varies_in_size() {
        let sizes: Vec<usize> = (0..1000u64).map(|i| cover(i.wrapping_mul(0x9E37_79B9_7F4A_7C15)).len()).collect();
        assert!(sizes.iter().all(|&n| (1..=12_001).contains(&n)));
        assert!(sizes.iter().filter(|&&n| n <= 201).count() > 600, "в основном короткие");
        assert!(sizes.iter().any(|&n| n > 3_000), "бывают и длинные");
        assert_eq!(decode(&cover(12345)), Some(Payload::Cover));
    }

    #[test]
    fn relays_roundtrip_and_checks() {
        let list = vec!["wss://a.example".to_string(), "wss://b.example/x".to_string()];
        assert_eq!(decode(&relays(&list)), Some(Payload::Relays(list.clone())));
        // Плохие адреса не уходят и не принимаются.
        let bad = vec!["http://x".to_string(), "wss://с пробелом".to_string(), "wss://ok.example".to_string()];
        assert_eq!(decode(&relays(&bad)), Some(Payload::Relays(vec!["wss://ok.example".into()])));
        let mut forged = vec![RELAYS, 1, 8];
        forged.extend_from_slice(b"ws://x.y");
        assert_eq!(decode(&forged), None);
        assert_eq!(decode(&[RELAYS, 0]), None, "пустой список не принимается");
        let onion = vec!["ws://abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnopqrstuv.onion".to_string()];
        assert_eq!(decode(&relays(&onion)), Some(Payload::Relays(onion)), "ws:// для .onion можно");
        assert!(!valid_relay("ws://onion.example.com"), "а для обычного адреса нельзя");
        assert!(!valid_relay("ws://.onion"));
        let many: Vec<String> = (0..9).map(|i| format!("wss://r{i}.example")).collect();
        assert_eq!(decode(&relays(&many)), Some(Payload::Relays(many[..MAX_RELAYS].to_vec())));
        assert_eq!(decode(&relays(&list)[..10]), None, "обрезанный");
    }

    #[test]
    fn media_roundtrip() {
        let info = MediaInfo {
            id: [1; 16],
            key: [2; 32],
            kind: MediaKind::Photo,
            size: 123_456,
            width: 1600,
            height: 1200,
            duration_ms: 0,
            thumb: vec![9; 300],
            name: String::new(),
        };
        let data = media(&info, "кот", 3600);
        assert_eq!(decode(&data), Some(Payload::Media { info: info.clone(), caption: "кот".into(), ttl: 3600 }));
        assert_eq!(decode(&data[..data.len() - 310]), None, "обрезанная миниатюра");
        let voice = MediaInfo { kind: MediaKind::Voice, width: 0, height: 0, duration_ms: 4200, thumb: vec![7; 48], ..info.clone() };
        assert_eq!(decode(&media(&voice, "", 0)), Some(Payload::Media { info: voice, caption: String::new(), ttl: 0 }), "голосовое");
        let huge = MediaInfo { size: crate::MAX_MEDIA as u32 + 1, ..info };
        assert_eq!(decode(&media(&huge, "", 0)), None);
    }
}
