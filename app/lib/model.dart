// Состояние приложения поверх движка: контакты, приглашения, связь, непрочитанное.

import 'dart:async';
import 'dart:convert';
import 'dart:io' show Platform;
import 'dart:typed_data';

import 'package:material_ui/material_ui.dart';

import 'background.dart';
import 'native.dart';
import 'platform.dart';
import 'sound.dart';
import 'theme.dart';
import 'i18n.dart';

class Contact {
  Contact.fromJson(Map<String, dynamic> j)
    : id = j['id'] as String,
      name = j['name'] as String,
      addedAt = j['added_at'] as int,
      safetyCode = j['safety_code'] as String,
      timer = j['timer'] as int? ?? 0,
      unread = j['unread'] as int? ?? 0,
      muted = j['muted'] as bool? ?? false,
      devices = j['devices'] as int? ?? 1,
      waiting = j['waiting'] as bool? ?? false;
  final String id;
  final String name;
  final int addedAt;
  final String safetyCode;

  /// Сколько устройств собеседника знает это устройство.
  final int devices;

  /// Контакт пришёл с главного устройства, а собеседник сюда ещё не отозвался.
  final bool waiting;

  /// Исчезающие сообщения: через сколько секунд стираются (0 — выключено).
  final int timer;

  /// Непрочитанных входящих (по отметке в хранилище, до 100).
  final int unread;

  /// Без звука: сообщения без звона и уведомлений.
  final bool muted;
}

/// Одно из моих устройств.
class MyDevice {
  MyDevice.fromJson(Map<String, dynamic> j)
    : identity = j['identity'] as String,
      name = j['name'] as String? ?? '',
      addedAt = j['added_at'] as int? ?? 0,
      self = j['this'] as bool? ?? false,
      main = j['main'] as bool? ?? false;
  final String identity;
  final String name;
  final int addedAt;

  /// Это устройство.
  final bool self;
  final bool main;
}

/// Мои устройства. Одно — значит, это и есть главное.
class MyDevices {
  MyDevices.fromJson(Map<String, dynamic> j)
    : main = j['main'] as bool? ?? true,
      removed = j['removed'] as bool? ?? false,
      list = (j['list'] as List? ?? []).map((d) => MyDevice.fromJson(d as Map<String, dynamic>)).toList();
  const MyDevices.single() : main = true, removed = false, list = const [];

  /// Это устройство главное: приглашает, создаёт группы, привязывает.
  final bool main;

  /// Это устройство отвязали на главном.
  final bool removed;
  final List<MyDevice> list;
}

/// Варианты таймера (как в движке, opal_engine::TIMERS).
const timerChoices = [0, 5 * 60, 60 * 60, 8 * 60 * 60, 24 * 60 * 60, 7 * 24 * 60 * 60, 30 * 24 * 60 * 60];

/// «5 минут», «1 час», «1 день»… 0 — «выключено».
String timerLabel(int secs) => switch (secs) {
  0 => tr('выключено'),
  300 => tr('5 минут'),
  3600 => tr('1 час'),
  28800 => tr('8 часов'),
  86400 => tr('1 день'),
  604800 => tr('1 неделя'),
  2592000 => tr('30 дней'),
  _ => tr('{n} мин', {'n': secs ~/ 60}),
};

/// Короткая метка для значка: «5м», «1ч», «8ч», «1д», «1н», «30д».
String timerShort(int secs) => switch (secs) {
  300 => tr('5м'),
  3600 => tr('1ч'),
  28800 => tr('8ч'),
  86400 => tr('1д'),
  604800 => tr('1н'),
  2592000 => tr('30д'),
  _ => '',
};

/// Участник группы. [identity] — ключ личности (hex), по нему узнаём автора сообщения.
class GroupMember {
  GroupMember.fromJson(Map<String, dynamic> j)
    : identity = j['identity'] as String,
      nick = j['nick'] as String,
      me = j['me'] as bool? ?? false,
      admin = j['admin'] as bool? ?? false,
      contact = j['contact'] as String?;
  final String identity;

  /// Имя, которое участник выбрал себе сам для этой группы.
  final String nick;
  final bool me;
  final bool admin;

  /// Не null — это мой контакт (его я знаю сам, а не со слов создателя).
  final String? contact;
}

/// Группа: общий адрес на релеях, состав ведёт создатель.
class Group {
  Group.fromJson(Map<String, dynamic> j)
    : id = j['id'] as String,
      name = j['name'] as String,
      admin = j['admin'] as bool? ?? false,
      joining = j['joining'] as bool? ?? false,
      left = j['left'] as bool? ?? false,
      timer = j['timer'] as int? ?? 0,
      unread = j['unread'] as int? ?? 0,
      muted = j['muted'] as bool? ?? false,
      addedAt = j['added_at'] as int,
      members = (j['members'] as List? ?? []).map((m) => GroupMember.fromJson(m as Map<String, dynamic>)).toList(),
      invited = (j['invited'] as List? ?? []).cast<String>();
  final String id;
  final String name;

  /// Я создатель: зову, убираю, переименовываю, ставлю таймер.
  final bool admin;

  /// Я согласился, создатель ещё не прислал состав.
  final bool joining;

  /// Я вышел, меня убрали или группу распустили.
  final bool left;
  final int timer;
  final int unread;
  final bool muted;
  final int addedAt;
  final List<GroupMember> members;

  /// У создателя: позванные контакты, которые ещё не ответили.
  final List<String> invited;

  GroupMember? member(String? identity) => identity == null ? null : members.where((m) => m.identity == identity).firstOrNull;

  /// Имя автора сообщения в этой группе.
  String nickOf(String? identity) => member(identity)?.nick ?? tr('бывший участник');

  /// Писать можно: я в составе.
  bool get active => !joining && !left;
}

/// Меня позвали в группу.
class GroupInvite {
  GroupInvite.fromJson(Map<String, dynamic> j)
    : group = j['group'] as String,
      name = j['name'] as String,
      from = j['from'] as String,
      fromName = j['from_name'] as String? ?? '',
      at = j['at'] as int;
  final String group;
  final String name;
  final String from;
  final String fromName;
  final int at;
}

class Pending {
  Pending.fromJson(Map<String, dynamic> j)
    : id = j['id'] as String,
      name = j['name'] as String,
      expiresAt = j['expires_at'] as int;
  final String id;
  final String name;
  final int expiresAt;
}

enum Delivery { sending, sent, failed, received }

enum MediaKind { photo, video, file, voice }

/// Фото, видео или файл в сообщении. Сам файл — у движка (`OpalEngine.media`).
class MediaInfo {
  MediaInfo.fromJson(Map<String, dynamic> j)
    : kind = MediaKind.values.byName(j['kind'] as String),
      size = j['size'] as int,
      width = j['width'] as int,
      height = j['height'] as int,
      durationMs = j['duration_ms'] as int,
      chunks = j['chunks'] as int,
      have = j['have'] as int,
      thumb = base64Decode(j['thumb'] as String),
      name = j['name'] as String? ?? '';
  final MediaKind kind;

  /// Имя файла (у фото и видео пустое).
  final String name;
  final int size;
  final int width;
  final int height;
  final int durationMs;
  final int chunks;

  /// Сколько частей уже пришло (у исходящего — все).
  int have;
  final Uint8List thumb;

  bool get complete => have >= chunks;

  /// Если размеры неизвестны (видео не разобрали) — квадрат.
  double get aspect => width > 0 && height > 0 ? width / height : 1;
}

/// «12,3 МБ», «340 КБ».
String fileSize(int bytes) {
  final en = I18n.lang == Lang.en;
  if (bytes < 1024 * 1024) return '${(bytes / 1024).ceil()} ${en ? 'KB' : 'КБ'}'; // i18n: нет
  final mb = (bytes / 1024 / 1024).toStringAsFixed(1);
  return en ? '$mb MB' : '${mb.replaceAll('.', ',')} МБ'; // i18n: нет
}

/// «0:42», «12:05».
String duration(int ms) {
  final s = (ms / 1000).round();
  return '${s ~/ 60}:${(s % 60).toString().padLeft(2, '0')}';
}

class ReactionChip {
  const ReactionChip(this.emoji, this.count, this.mine);
  final String emoji;
  final int count;
  final bool mine;
}

/// Какие реакции бывают (тот же набор, что в движке: другие отбрасываются).
const reactionSet = ['👍', '❤️', '😂', '😮', '😢', '🙏', '🔥', '👎'];

class Msg {
  Msg.fromJson(Map<String, dynamic> j)
    : seq = j['seq'] as int,
      contact = j['contact'] as String,
      outgoing = j['outgoing'] as bool,
      at = j['at'] as int,
      state = Delivery.values.byName(j['state'] as String),
      text = j['text'] as String,
      expiresAt = j['expires_at'] as int? ?? 0,
      timer = j['timer'] as int?,
      media = j['media'] == null ? null : MediaInfo.fromJson(j['media'] as Map<String, dynamic>),
      unsend = j['unsend'] as bool? ?? false,
      reply = j['reply'] == null ? null : Quote.fromJson(j['reply'] as Map<String, dynamic>),
      edited = j['edited'] as bool? ?? false,
      quotable = j['quotable'] as bool? ?? false,
      author = j['author'] as String?,
      reactions = [
        for (final r in (j['reactions'] as List?) ?? const [])
          ReactionChip(r['emoji'] as String, r['count'] as int? ?? 1, r['mine'] as bool? ?? false),
      ];
  final int seq;
  final String contact;
  final bool outgoing;
  final int at;
  Delivery state;
  final String text;

  /// Когда сотрётся (0 — никогда).
  final int expiresAt;

  /// Не null — служебное «таймер исчезающих сообщений стал N секунд».
  final int? timer;

  bool get isNotice => timer != null;

  /// Фото или видео; [text] тогда — подпись.
  final MediaInfo? media;

  /// Исходящий файл: какая доля уже ушла на релеи (null — всё ушло или не начинали).
  double? sending;

  /// Можно «удалить у всех» (своё сообщение этой версии Опала).
  final bool unsend;

  /// Ответ на сообщение: цитата из него.
  final Quote? reply;

  /// Отправитель исправил текст.
  final bool edited;

  /// На сообщение можно ответить (оно пришло или ушло через релей).
  final bool quotable;

  /// В группе: ключ личности автора (hex). В личной переписке — null.
  final String? author;

  /// Реакции: по эмодзи — сколько и есть ли моя.
  final List<ReactionChip> reactions;

  /// Моя реакция (если есть).
  String? get myReaction => reactions.where((r) => r.mine).firstOrNull?.emoji;

  /// Своё текстовое сообщение, отправленное меньше суток назад, — можно исправить.
  bool get editable =>
      outgoing && media == null && !isNotice && unsend && DateTime.now().millisecondsSinceEpoch ~/ 1000 - at < 24 * 3600;

  /// Текст служебной отметки о таймере. В группе таймер ставит только создатель.
  String get notice => noticeIn(group: false);

  String noticeIn({required bool group}) {
    final t = timer ?? 0;
    if (outgoing) {
      return t == 0 ? tr('Вы выключили исчезающие сообщения') : tr('Вы включили исчезающие сообщения: {timer}', {'timer': timerLabel(t)});
    }
    if (group) {
      return t == 0
          ? tr('Создатель группы выключил исчезающие сообщения')
          : tr('Создатель группы включил исчезающие сообщения: {timer}', {'timer': timerLabel(t)});
    }
    return t == 0
        ? tr('Собеседник выключил исчезающие сообщения')
        : tr('Собеседник включил исчезающие сообщения: {timer}', {'timer': timerLabel(t)});
  }

  /// Для списка чатов.
  String get preview => previewIn(null);

  /// В группе входящее подписано именем автора: «Боб: привет».
  String previewIn(Group? group) {
    if (isNotice) return noticeIn(group: group != null);
    final author = group == null ? '' : group.nickOf(this.author);
    final who = outgoing ? tr('Вы: ') : group == null ? '' : '$author: ';
    final line = text.replaceAll('\n', ' ');
    final m = media;
    if (m == null) return '$who$line';
    final what = switch (m.kind) {
      MediaKind.photo => tr('Фото'),
      MediaKind.video => tr('Видео'),
      MediaKind.file => m.name.isEmpty ? tr('Файл') : m.name,
      MediaKind.voice => tr('Голосовое сообщение'),
    };
    return line.isEmpty ? '$who$what' : '$who$what · $line';
  }
}

/// Цитата в ответе: кусок исходного сообщения и чьё оно.
class Quote {
  Quote.fromJson(Map<String, dynamic> j)
    : text = j['quote'] as String? ?? '',
      mine = j['mine'] as bool? ?? false,
      author = j['author'] as String?;
  final String text;

  /// Исходное сообщение — моё.
  final bool mine;

  /// В группе: чьё исходное сообщение (ключ личности, hex).
  final String? author;
}

/// Состояние сети. Тексты хранятся по-русски и переводятся при показе — чтобы
/// после смены языка в настройках не остался старый.
class NetState {
  const NetState(this.luster, this._label, [this._detail, this.percent]);
  final Luster luster;
  final String _label;
  final String? _detail;
  final Object? percent;

  String get label => tr(_label, {'percent': percent});

  /// Путь (имя от движка: «Tor напрямую», «Snowflake»…) или пояснение.
  String? get detail => _detail == null ? null : tr(_detail);

  static NetState fromJson(Map<String, dynamic> s) {
    final d = s['detail'] as String?;
    final pct = s['percent'];
    return switch (s['state']) {
      'online' => NetState(Luster.play, 'В сети', d),
      'trying' => NetState(Luster.milky, pct == null ? 'Подключение' : 'Подключение {percent}%', d, pct),
      'offline' => const NetState(Luster.dull, 'Нет связи', 'сообщения подождут'),
      _ => const NetState(Luster.milky, 'Запуск Tor'),
    };
  }
}

/// Почему, скорее всего, нет связи — показываем, когда все пути в Tor не сработали.
enum NetHint {
  /// Включён VPN, а он часто не пропускает Tor.
  vpn(
    'Похоже, VPN не пропускает Tor',
    'Выберите в VPN другой сервер или ненадолго выключите его. Опал и без VPN ходит только через Tor — '
        'ни собеседники, ни релеи вашего адреса не увидят.',
  ),

  /// Подключение через мост идёт дольше обычного — объясняем, что всё в порядке.
  detour(
    'Обхожу блокировку',
    'Похоже, Tor здесь закрыт, и Опал подключается через мост. В первый раз это может занять '
        'пару минут, потом — быстрее.',
  ),

  /// VPN нет, все встроенные пути не сработали.
  blocked(
    'Пока не получается подключиться',
    'Опал перепробовал встроенные обходы блокировок и скоро попробует снова. '
        'Если так и не выйдет — нажмите здесь: можно добавить свой мост.',
  );

  const NetHint(this._title, this._text);
  final String _title;
  final String _text;

  String get title => tr(_title);
  String get text => tr(_text);
}

class OpalModel extends ChangeNotifier {
  OpalModel(this.device);

  final Device device;
  OpalEngine? _engine;
  StreamSubscription<Map<String, dynamic>>? _sub;

  /// 0 — хранилища нет, 1 — без PIN, 2 — с PIN.
  int storeKind = 0;
  NetState net = const NetState(Luster.milky, 'Запуск Tor');
  List<Contact> contacts = [];
  List<Pending> pending = [];
  List<Group> groups = [];
  List<GroupInvite> groupInvites = [];
  MyDevices devices = const MyDevices.single();
  final Map<String, Msg> last = {};
  final Map<String, int> unread = {};
  final Map<String, Set<String>> relays = {};

  /// Чат, открытый на экране, — в нём сообщения сразу прочитаны.
  String? visibleChat;

  /// Исчезающие сообщения, с которыми начнётся новый чат (0 — без них).
  int newChatTimer = 7 * 24 * 60 * 60;

  /// Маскировочный трафик: пустышки собеседникам в случайные моменты.
  bool cover = true;

  bool get unlocked => _engine != null;
  OpalEngine get engine => _engine!;
  Stream<Map<String, dynamic>> get events => _engine!.events;

  Future<int> probe() async => storeKind = await storeState(device.storePath);

  /// Открыть (или создать) хранилище и запустить движок.
  Future<void> unlock({String? pin, bool create = false}) async {
    final engine = await OpalEngine.open({
      'store_path': device.storePath,
      ...device.keyConfig,
      'pin': pin,
      'create': create,
      'tor_dir': device.torDir,
      'pt_dir': device.ptDir,
      'country': device.country,
      'device_name': Platform.isAndroid ? tr('Телефон') : tr('Компьютер'),
      'direct': device.testRelay != null,
      if (device.testRelay != null) 'connect_override': device.testRelay,
    });
    _engine = engine;
    _sub = engine.events.listen(_onEvent);
    net = NetState.fromJson(await engine.call('status') as Map<String, dynamic>);
    final options = await engine.call('options') as Map<String, dynamic>;
    newChatTimer = options['new_chat_timer'] as int? ?? newChatTimer;
    cover = options['cover'] as bool? ?? cover;
    await refresh();
    storeKind = pin == null ? 1 : 2;
    Background.instance.apply();
  }

  Future<void> refresh() async {
    final e = _engine;
    if (e == null) return;
    final c = (await e.call('contacts') as List).map((j) => Contact.fromJson(j as Map<String, dynamic>)).toList();
    final p = (await e.call('pending') as List).map((j) => Pending.fromJson(j as Map<String, dynamic>)).toList();
    final g = (await e.call('groups') as List).map((j) => Group.fromJson(j as Map<String, dynamic>)).toList();
    final gi = (await e.call('group_invites') as List).map((j) => GroupInvite.fromJson(j as Map<String, dynamic>)).toList();
    devices = MyDevices.fromJson(await e.call('devices') as Map<String, dynamic>);
    pinned = (await e.call('pinned') as List).cast<String>();
    for (final id in [...c.map((x) => x.id), ...g.map((x) => x.id)]) {
      final m = await e.call('messages', {'contact': id, 'limit': 1}) as List;
      if (m.isNotEmpty) last[id] = Msg.fromJson(m.first as Map<String, dynamic>);
    }
    contacts = c..sort((a, b) => (last[b.id]?.at ?? b.addedAt).compareTo(last[a.id]?.at ?? a.addedAt));
    groups = g;
    groupInvites = gi;
    unread
      ..clear()
      ..addAll({for (final x in c) if (x.unread > 0 && x.id != visibleChat) x.id: x.unread})
      ..addAll({for (final x in g) if (x.unread > 0 && x.id != visibleChat) x.id: x.unread});
    pending = p;
    notifyListeners();
  }

  void _onEvent(Map<String, dynamic> e) {
    switch (e['type']) {
      case 'network':
        final status = e['status'] as Map<String, dynamic>;
        net = NetState.fromJson(status);
        if (status['state'] == 'online') {
          _detour?.cancel();
          _detour = null;
          netHint = null;
        }
        if (status['state'] == 'trying') _noteTrying(status['detail'] as String?);
        if (status['state'] == 'offline') _explainOffline();
      case 'message':
        final m = Msg.fromJson(e['message'] as Map<String, dynamic>);
        last[m.contact] = m;
        if (m.isNotice) {
          // Таймер чата сменился — перечитать контакты (таймер хранится в них).
          unawaited(refresh());
          return;
        }
        if (!m.outgoing && m.contact != visibleChat) unread[m.contact] = (unread[m.contact] ?? 0) + 1;
        if (!m.outgoing && m.contact == visibleChat) unawaited(_markReadInStore(m.contact));
        final g = group(m.contact);
        if (!m.outgoing && (g?.muted ?? contact(m.contact)?.muted) != true) {
          // Окно скрыто — вместо перезвона уведомление (у него свой звук).
          // Контакт «без звука» — ни того, ни другого, только счётчик.
          if (Background.instance.visible || !Background.available) Sounds.instance.chime();
          Background.instance.incoming(g?.name ?? contact(m.contact)?.name ?? tr('контакта'));
        }
        _bump(m.contact);
      case 'edited':
        final m = Msg.fromJson(e['message'] as Map<String, dynamic>);
        if (last[m.contact]?.seq == m.seq) last[m.contact] = m;
      case 'delivery':
        final l = last[e['contact']];
        if (l != null && l.seq == e['seq']) l.state = Delivery.values.byName(e['state'] as String);
      case 'expired' || 'deleted':
        final id = e['contact'] as String;
        final seqs = (e['seqs'] as List).cast<int>();
        if (seqs.contains(last[id]?.seq)) {
          last.remove(id);
          unawaited(_reloadLast(id));
        }
      case 'relay':
        final set = relays.putIfAbsent(e['contact'] as String, () => {});
        e['connected'] == true ? set.add(e['relay'] as String) : set.remove(e['relay']);
      case 'contact_added' || 'invite_expired' || 'resync' || 'group_changed' || 'devices_changed':
        unawaited(refresh());
        return;
      case 'group_invited':
        unawaited(refresh());
        if (Background.instance.visible || !Background.available) Sounds.instance.chime();
        return;
      default:
        return;
    }
    notifyListeners();
  }

  Future<void> _reloadLast(String id) async {
    final e = _engine;
    if (e == null) return;
    final m = await e.call('messages', {'contact': id, 'limit': 1}) as List;
    if (m.isNotEmpty) last[id] = Msg.fromJson(m.first as Map<String, dynamic>);
    notifyListeners();
  }

  /// Включить, сменить или выключить (0) исчезающие сообщения в чате.
  Future<Msg> setTimer(String contact, int secs) async {
    final m = Msg.fromJson(await engine.call('set_timer', {'contact': contact, 'secs': secs}) as Map<String, dynamic>);
    await refresh();
    return m;
  }

  /// Удалить сообщение; `everyone` — и у собеседника.
  Future<void> deleteMessage(String contact, int seq, {required bool everyone}) async {
    await engine.call('delete_message', {'contact': contact, 'seq': seq, 'everyone': everyone});
  }

  /// Поднять контакт наверх списка.
  void _bump(String id) {
    // Группы сортирует [chats] по последнему сообщению.
    final i = contacts.indexWhere((c) => c.id == id);
    if (i > 0) contacts.insert(0, contacts.removeAt(i));
  }

  void pinChanged({required bool hasPin}) {
    storeKind = hasPin ? 2 : 1;
    notifyListeners();
  }

  void markRead(String id) {
    unawaited(_markReadInStore(id));
    if (unread.remove(id) != null) notifyListeners();
  }

  /// Отметка «прочитано» в хранилище: после перезапуска счётчик не вернётся.
  Future<void> _markReadInStore(String id) async {
    try {
      await _engine?.call('mark_read', {'contact': id});
    } catch (_) {}
  }

  Future<void> setNewChatTimer(int secs) async {
    await engine.call('set_options', {'new_chat_timer': secs});
    newChatTimer = secs;
    notifyListeners();
  }

  /// Контакт «без звука»: сообщения приходят молча.
  Future<void> setMuted(String id, bool on) async {
    await engine.call('set_muted', {'contact': id, 'muted': on});
    await refresh();
  }

  Future<void> setCover(bool on) async {
    await engine.call('set_options', {'cover': on});
    cover = on;
    notifyListeners();
  }

  /// Подсказка, почему нет связи; держится, пока связь не появится.
  NetHint? netHint;

  /// Если подключение через мост затянулось — подсказка «Обхожу блокировку».
  Timer? _detour;

  void _noteTrying(String? route) {
    if (route == null || route == 'Tor напрямую' || netHint != null || _detour != null) return;
    _detour = Timer(const Duration(seconds: 20), () {
      _detour = null;
      if (net.luster != Luster.play && netHint == null) {
        netHint = NetHint.detour;
        notifyListeners();
      }
    });
  }

  Future<void> _explainOffline() async {
    netHint = await Device.vpnActive() ? NetHint.vpn : NetHint.blocked;
    notifyListeners();
  }

  Contact? contact(String id) => contacts.where((c) => c.id == id).firstOrNull;

  Group? group(String id) => groups.where((g) => g.id == id).firstOrNull;

  /// Название переписки: имя контакта или группы.
  String? chatName(String id) => contact(id)?.name ?? group(id)?.name;

  /// Контакты и группы вперемешку: закреплённые сверху (по порядку закрепления),
  /// остальные — свежие сверху.
  List<Object> get chats {
    String id(Object x) => switch (x) {
      Contact c => c.id,
      Group g => g.id,
      _ => '',
    };
    int at(Object x) => switch (x) {
      Contact c => last[c.id]?.at ?? c.addedAt,
      Group g => last[g.id]?.at ?? g.addedAt,
      _ => 0,
    };
    int rank(Object x) {
      final i = pinned.indexOf(id(x));
      return i < 0 ? pinned.length : i;
    }

    return <Object>[...contacts, ...groups]..sort((a, b) {
      final r = rank(a).compareTo(rank(b));
      return r != 0 ? r : at(b).compareTo(at(a));
    });
  }

  /// Закреплённые чаты этого устройства.
  List<String> pinned = [];

  bool isPinned(String id) => pinned.contains(id);

  Future<void> setPinned(String id, bool on) async {
    await engine.call('set_pinned', {'contact': id, 'on': on});
    await refresh();
  }

  /// Черновики: только в памяти, до закрытия Опала. На диск недописанное не
  /// попадает — ни открытым текстом, ни зашифрованным.
  final Map<String, String> drafts = {};

  void setDraft(String id, String text) {
    final before = drafts[id] ?? '';
    final t = text.trim().isEmpty ? '' : text;
    if (t == before) return;
    t.isEmpty ? drafts.remove(id) : drafts[id] = t;
    // Зовут из dispose экрана чата: дерево виджетов в этот момент заперто.
    scheduleMicrotask(notifyListeners);
  }

  /// Моя реакция на сообщение (пустая — убрать).
  Future<Msg> react(String contact, int seq, String emoji) async {
    final j = await engine.call('react', {'contact': contact, 'seq': seq, 'emoji': emoji});
    return Msg.fromJson(j as Map<String, dynamic>);
  }

  // --- Мои устройства ---

  /// Это устройство новое: ссылка (и QR) для главного.
  Future<String> deviceLink() async {
    final r = await engine.call('device_link') as Map<String, dynamic>;
    return r['link'] as String;
  }

  /// На главном: привязать новое устройство по его ссылке.
  Future<void> linkDevice(String link, String name) async {
    await engine.call('link_device', {'link': link, 'name': name});
    await refresh();
  }

  /// На главном: отвязать устройство.
  Future<void> unlinkDevice(String identity) async {
    await engine.call('unlink_device', {'identity': identity});
    await refresh();
  }

  // --- Группы ---

  Future<String> createGroup(String name, String nick) async {
    final r = await engine.call('create_group', {'name': name, 'nick': nick}) as Map<String, dynamic>;
    await refresh();
    return r['group'] as String;
  }

  Future<void> inviteToGroup(String group, String contact) async {
    await engine.call('invite_to_group', {'group': group, 'contact': contact});
    await refresh();
  }

  Future<void> acceptGroupInvite(String group, String nick) async {
    await engine.call('accept_group_invite', {'group': group, 'nick': nick});
    await refresh();
  }

  Future<void> declineGroupInvite(String group) async {
    await engine.call('decline_group_invite', {'group': group});
    await refresh();
  }

  Future<void> removeFromGroup(String group, String identity) async {
    await engine.call('remove_from_group', {'group': group, 'identity': identity});
    await refresh();
  }

  Future<void> leaveGroup(String group) async {
    await engine.call('leave_group', {'group': group});
    await refresh();
  }

  Future<void> deleteGroup(String group) async {
    await engine.call('delete_group', {'group': group});
    last.remove(group);
    await refresh();
  }

  Future<void> renameGroup(String group, String name) async {
    await engine.call('rename', {'contact': group, 'name': name});
    await refresh();
  }

  /// Закрыть хранилище (замок). Вернуться можно только с PIN.
  Future<void> lock() async {
    final e = _engine;
    if (e == null) return;
    await _sub?.cancel();
    _engine = null;
    _clear();
    await e.close();
    Background.instance.pause();
    notifyListeners();
  }

  /// Расколоть камень: стереть всё.
  Future<void> wipe() async {
    final e = _engine;
    if (e == null) return;
    await _sub?.cancel();
    await e.wipe();
    Background.instance.pause();
    _engine = null;
    _clear();
    storeKind = 0;
    notifyListeners();
  }

  void _clear() {
    contacts = [];
    pending = [];
    groups = [];
    groupInvites = [];
    devices = const MyDevices.single();
    last.clear();
    unread.clear();
    relays.clear();
    visibleChat = null;
  }
}

/// Доступ к модели из виджетов.
class OpalScope extends InheritedNotifier<OpalModel> {
  const OpalScope({super.key, required OpalModel model, required super.child}) : super(notifier: model);

  static OpalModel of(BuildContext context) => context.dependOnInheritedWidgetOfExactType<OpalScope>()!.notifier!;
  static OpalModel read(BuildContext context) => context.getInheritedWidgetOfExactType<OpalScope>()!.notifier!;
}

/// Понятный текст для ошибки движка.
String humanError(Object e) {
  if (e is! OpalError) return tr('Что-то пошло не так: {e}', {'e': e});
  return switch (e.kind) {
    'wrong_pin' => tr('Неверный PIN'),
    'invite_expired' => tr('Срок приглашения истёк — попросите новое'),
    'invite' => tr('Это не похоже на приглашение Опала. Проверьте, что ссылка скопирована целиком'),
    'too_long' => tr('Сообщение слишком длинное'),
    'cannot_edit' => tr('Это сообщение уже нельзя изменить'),
    'not_admin' => tr('Это может только создатель группы'),
    'group_full' => tr('В группе уже 50 участников'),
    'not_main' => tr('Это можно только на главном устройстве'),
    'too_many_pinned' => tr('Закрепить можно не больше пяти чатов'),
    'too_many_devices' => tr('Устройств уже пять — сначала отвяжите одно'),
    'not_empty' => tr('Привязать можно только новый Опал, без контактов и групп'),
    'not_ready' => tr('Это устройство ещё подключается к группе — подождите немного'),
    'empty' => tr('Пустое сообщение'),
    'unknown_contact' => tr('Контакт не найден'),
    'device_key' => tr('Ключ устройства не подходит: {message}', {'message': e.message}),
    'bridges' => tr('Строка моста не подходит: {message}', {'message': e.message}),
    'duress_same' => tr('PIN под принуждением должен отличаться от обычного'),
    'too_large' => tr('Файл больше 20 МБ'),
    'not_mp4' => tr('Пока можно отправлять только видео MP4 или MOV — так снимает камера телефона'),
    'media' => tr('Файл повреждён или не открывается'),
    'no_country' => tr('Выберите страну — по ней Tor Project подбирает мосты'),
    'offline' => tr('Опал ещё не подключился к Tor. Попробуйте, когда камень засветится'),
    'network' => tr('Не получилось связаться: {message}', {'message': e.message}),
    _ => e.message,
  };
}
