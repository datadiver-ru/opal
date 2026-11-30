// Переписка с одним контактом.

import 'dart:async';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../backdrop.dart';
import '../media.dart';
import '../model.dart';
import '../sound.dart';
import '../theme.dart';
import '../voice.dart';
import 'chats.dart';
import 'contact.dart';
import 'group.dart';
import 'media_view.dart';
import 'search.dart';
import '../i18n.dart';

class ChatScreen extends StatefulWidget {
  const ChatScreen({super.key, required this.contactId, this.embedded = false});
  final String contactId;

  /// Внутри двухпанельного окна — без кнопки «назад».
  final bool embedded;

  @override
  State<ChatScreen> createState() => _ChatScreenState();
}

class _ChatScreenState extends State<ChatScreen> {
  final List<Msg> _msgs = [];
  final _input = TextEditingController();
  final _focus = FocusNode();
  final _scroll = ScrollController();
  StreamSubscription<Map<String, dynamic>>? _sub;
  late final OpalModel _model;
  bool _hasMore = true;
  bool _loading = false;

  /// Готовим фото или видео к отправке (сжатие, шифрование).
  bool _preparing = false;

  /// Отвечаем на это сообщение (полоска над полем ввода).
  Msg? _replyTo;

  /// Исправляем это своё сообщение.
  Msg? _editing;

  /// Загруженные фото этого чата (видео не держим — оно большое).
  final Map<int, Future<Uint8List?>> _photos = {};

  static const _page = 50;

  @override
  void initState() {
    super.initState();
    _model = OpalScope.read(context);
    _model.visibleChat = widget.contactId;
    _input.text = _model.drafts[widget.contactId] ?? '';
    WidgetsBinding.instance.addPostFrameCallback((_) => _model.markRead(widget.contactId));
    _sub = _model.events.listen(_onEvent);
    _scroll.addListener(() {
      if (_scroll.position.pixels > _scroll.position.maxScrollExtent - 300) _older();
    });
    _older();
  }

  @override
  void dispose() {
    if (_model.visibleChat == widget.contactId) _model.visibleChat = null;
    // Недописанное остаётся черновиком (кроме исправления своего сообщения).
    _model.setDraft(widget.contactId, _editing == null ? _input.text : '');
    _sub?.cancel();
    // Ушли из чата — недозаписанное голосовое пропадает, играющее замолкает.
    VoiceRecorder.instance.cancel();
    VoicePlayer.instance.stop();
    _input.dispose();
    _focus.dispose();
    _scroll.dispose();
    super.dispose();
  }

  void _onEvent(Map<String, dynamic> e) {
    if (!mounted) return;
    if (e['type'] == 'message') {
      final m = _uploading(Msg.fromJson(e['message'] as Map<String, dynamic>));
      if (m.contact != widget.contactId || _msgs.any((x) => x.seq == m.seq)) return;
      setState(() => _msgs.add(m));
      _model.markRead(widget.contactId);
    } else if (e['type'] == 'edited') {
      final m = Msg.fromJson(e['message'] as Map<String, dynamic>);
      if (m.contact == widget.contactId) _replace(m);
    } else if (e['type'] == 'progress' && e['contact'] == widget.contactId) {
      final m = _msgs.where((x) => x.seq == e['seq']).firstOrNull;
      final media = m?.media;
      if (m == null || media == null) return;
      final done = e['done'] as int, total = e['total'] as int;
      setState(() {
        if (m.outgoing) {
          m.sending = done >= total ? null : done / total;
        } else {
          media.have = done;
        }
      });
    } else if ((e['type'] == 'expired' || e['type'] == 'deleted') && e['contact'] == widget.contactId) {
      final gone = (e['seqs'] as List).cast<int>().toSet();
      setState(() => _msgs.removeWhere((m) => gone.contains(m.seq)));
    } else if (e['type'] == 'delivery' && e['contact'] == widget.contactId) {
      final m = _msgs.where((x) => x.seq == e['seq']).firstOrNull;
      if (m != null) {
        setState(() {
          m.state = Delivery.values.byName(e['state'] as String);
          if (m.state != Delivery.sending) m.sending = null;
        });
      }
    }
  }

  /// Подменить сообщение в списке (после правки).
  void _replace(Msg m) {
    final i = _msgs.indexWhere((x) => x.seq == m.seq);
    if (i < 0) return;
    setState(() => _msgs[i] = m);
  }

  /// Исходящий файл ещё уходит — показываем ход отправки (сначала без процентов).
  static Msg _uploading(Msg m) {
    if (m.outgoing && m.media != null && m.state == Delivery.sending) m.sending ??= 0;
    return m;
  }

  Future<Uint8List?> _load(int seq) {
    final photo = _msgs.where((x) => x.seq == seq).firstOrNull?.media?.kind == MediaKind.photo;
    if (!photo) return _model.engine.media(widget.contactId, seq);
    return _photos[seq] ??= _model.engine.media(widget.contactId, seq).then((b) {
      if (b == null) _photos.remove(seq);
      return b;
    });
  }

  Future<Uint8List?> _wav(int seq) => _model.engine.media(widget.contactId, seq, wav: true);

  Future<void> _micStart() async {
    await VoicePlayer.instance.stop();
    try {
      await VoiceRecorder.instance.start(onLimit: _micSend);
    } on MicError catch (e) {
      _snack(e.reason == 'denied' ? tr('Нет разрешения на микрофон') : tr('Микрофон недоступен'));
    } catch (_) {
      _snack(tr('Микрофон недоступен'));
    }
  }

  bool _micSending = false;

  Future<void> _micSend() async {
    if (_micSending) return;
    _micSending = true;
    try {
      final elapsed = VoiceRecorder.instance.elapsed;
      final pcm = await VoiceRecorder.instance.stop();
      if (pcm == null) return;
      try {
        if (elapsed < const Duration(milliseconds: 700) || pcm.length < voiceRate) {
          _snack(tr('Голосовое слишком короткое'));
          return;
        }
        final m = _uploading(
          Msg.fromJson(
            await _model.engine.sendMedia({'contact': widget.contactId, 'kind': 'voice', 'rate': voiceRate}, pcm)
                as Map<String, dynamic>,
          ),
        );
        if (mounted && !_msgs.any((x) => x.seq == m.seq)) setState(() => _msgs.add(m));
      } finally {
        pcm.fillRange(0, pcm.length, 0);
      }
    } catch (e) {
      _snack(humanError(e));
    } finally {
      _micSending = false;
    }
  }

  /// Долгое нажатие (или правая кнопка) на сообщении.
  Future<void> _menu(Msg m) async {
    final g = _model.group(widget.contactId);
    final group = g != null;
    final active = (g?.active ?? true) && !(_model.contact(widget.contactId)?.waiting ?? false);
    final uploading = m.outgoing && m.media != null && m.state == Delivery.sending;
    final forwardable = m.media == null ? m.text.isNotEmpty : m.media!.complete && !uploading;
    final action = await showModalBottomSheet<String>(
      context: context,
      backgroundColor: Stone.graphite2,
      showDragHandle: true,
      builder: (context) => SafeArea(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            if (m.quotable && active)
              Padding(
                padding: const EdgeInsets.fromLTRB(12, 0, 12, 6),
                child: Wrap(
                  alignment: WrapAlignment.center,
                  spacing: 4,
                  children: [
                    for (final r in reactionSet)
                      InkWell(
                        borderRadius: BorderRadius.circular(22),
                        onTap: () => Navigator.of(context).pop('react:$r'),
                        child: Container(
                          padding: const EdgeInsets.all(8),
                          decoration: BoxDecoration(
                            shape: BoxShape.circle,
                            color: m.myReaction == r ? Stone.blue.withValues(alpha: .25) : null,
                          ),
                          child: Text(r, style: const TextStyle(fontSize: 24)),
                        ),
                      ),
                  ],
                ),
              ),
            if (m.quotable)
              ListTile(
                leading: const Icon(Icons.reply_rounded),
                title: Text(tr('Ответить')),
                onTap: () => Navigator.of(context).pop('reply'),
              ),
            if (m.editable)
              ListTile(
                leading: const Icon(Icons.edit_outlined),
                title: Text(tr('Изменить')),
                onTap: () => Navigator.of(context).pop('edit'),
              ),
            if (forwardable)
              ListTile(
                leading: const Icon(Icons.shortcut_rounded),
                title: Text(tr('Переслать')),
                onTap: () => Navigator.of(context).pop('forward'),
              ),
            if (m.text.isNotEmpty)
              ListTile(
                leading: const Icon(Icons.copy_rounded),
                title: Text(tr('Копировать текст')),
                onTap: () => Navigator.of(context).pop('copy'),
              ),
            if (uploading)
              ListTile(
                leading: const Icon(Icons.cancel_outlined, color: Stone.danger),
                title: Text(tr('Отменить отправку')),
                subtitle: Text(group ? tr('Файл исчезнет у всех участников') : tr('Файл исчезнет и у вас, и у собеседника')),
                onTap: () => Navigator.of(context).pop('all'),
              )
            else ...[
              ListTile(
                leading: const Icon(Icons.delete_outline_rounded),
                title: Text(tr('Удалить у меня')),
                onTap: () => Navigator.of(context).pop('me'),
              ),
              if (m.unsend)
                ListTile(
                  leading: const Icon(Icons.delete_forever_outlined, color: Stone.danger),
                  title: Text(tr('Удалить у всех')),
                  subtitle: Text(group
                      ? tr('Сообщение исчезнет у участников, когда их Опал будет в сети')
                      : tr('Сообщение исчезнет и у собеседника, когда его Опал будет в сети')),
                  onTap: () => Navigator.of(context).pop('all'),
                ),
            ],
          ],
        ),
      ),
    );
    if (action == null || !mounted) return;
    if (action == 'reply' || action == 'edit') {
      setState(() {
        _replyTo = action == 'reply' ? m : null;
        _editing = action == 'edit' ? m : null;
      });
      if (action == 'edit') {
        _input.text = m.text;
        _input.selection = TextSelection.collapsed(offset: m.text.length);
      }
      _focus.requestFocus();
      return;
    }
    if (action == 'forward') {
      await _forward(m);
      return;
    }
    if (action.startsWith('react:')) {
      final emoji = action.substring(6);
      await _react(m, m.myReaction == emoji ? '' : emoji);
      return;
    }
    if (action == 'copy') {
      await Clipboard.setData(ClipboardData(text: m.text));
      _snack(tr('Текст скопирован'));
      return;
    }
    try {
      await _model.deleteMessage(widget.contactId, m.seq, everyone: action == 'all');
      if (mounted) {
        setState(() {
          _msgs.removeWhere((x) => x.seq == m.seq);
          _photos.remove(m.seq);
        });
      }
    } catch (e) {
      _snack(humanError(e));
    }
  }

  /// Поставить (или убрать — пустой) свою реакцию.
  Future<void> _react(Msg m, String emoji) async {
    try {
      _replace(await _model.react(widget.contactId, m.seq, emoji));
    } catch (e) {
      _snack(humanError(e));
    }
  }

  void _snack(String text) {
    if (mounted) ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(text)));
  }

  /// Скрепка: фото (и видео) или любой файл.
  Future<void> _attach() async {
    if (_preparing) return;
    final what = await showModalBottomSheet<String>(
      context: context,
      backgroundColor: Stone.graphite2,
      showDragHandle: true,
      builder: (context) => SafeArea(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            ListTile(
              leading: const Icon(Icons.photo_outlined),
              title: Text(MediaPicker.videos ? tr('Фото или видео') : tr('Фото')),
              subtitle: Text(tr('Без места съёмки и других следов')),
              onTap: () => Navigator.of(context).pop('media'),
            ),
            ListTile(
              leading: const Icon(Icons.insert_drive_file_outlined),
              title: Text(tr('Файл')),
              subtitle: Text(tr('Любой, до 20 МБ, как есть')),
              onTap: () => Navigator.of(context).pop('file'),
            ),
          ],
        ),
      ),
    );
    if (!mounted) return;
    if (what == 'media') await _attachMedia();
    if (what == 'file') await _attachFile();
  }

  Future<void> _attachFile() async {
    setState(() => _preparing = true);
    final PickedFile? picked;
    try {
      picked = await MediaPicker.pickFile();
    } on MediaError catch (e) {
      _snack(e.message);
      return;
    } finally {
      if (mounted) setState(() => _preparing = false);
    }
    if (picked == null || !mounted) return;
    final caption = await confirmFile(context, picked);
    if (caption == null || !mounted) {
      picked.data.fillRange(0, picked.data.length, 0);
      return;
    }
    setState(() => _preparing = true);
    try {
      final m = _uploading(
        Msg.fromJson(
          await _model.engine.sendMedia(
                {'contact': widget.contactId, 'kind': 'file', 'name': picked.name, 'caption': caption},
                picked.data,
              )
              as Map<String, dynamic>,
        ),
      );
      if (mounted && !_msgs.any((x) => x.seq == m.seq)) setState(() => _msgs.add(m));
    } catch (e) {
      _snack(humanError(e));
    } finally {
      picked.data.fillRange(0, picked.data.length, 0);
      if (mounted) setState(() => _preparing = false);
    }
  }

  /// Переслать сообщение другому контакту (или сюда же). Фото уходит новой копией.
  Future<void> _forward(Msg m) async {
    final contacts = _model.contacts;
    final groups = _model.groups.where((g) => g.active).toList();
    final to = await showModalBottomSheet<String>(
      context: context,
      backgroundColor: Stone.graphite2,
      showDragHandle: true,
      isScrollControlled: true,
      builder: (context) => SafeArea(
        child: ConstrainedBox(
          constraints: BoxConstraints(maxHeight: MediaQuery.of(context).size.height * .7),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Padding(
                padding: const EdgeInsets.fromLTRB(24, 0, 24, 8),
                child: Text(tr('Переслать'), style: const TextStyle(fontSize: 18, fontWeight: FontWeight.w600)),
              ),
              Flexible(
                child: ListView(
                  shrinkWrap: true,
                  children: [
                    for (final c in contacts)
                      ListTile(
                        leading: Avatar(name: c.name, size: 36),
                        title: Text(c.name, maxLines: 1, overflow: TextOverflow.ellipsis),
                        onTap: () => Navigator.of(context).pop(c.id),
                      ),
                    for (final g in groups)
                      ListTile(
                        leading: Avatar(name: g.name, size: 36, group: true),
                        title: Text(g.name, maxLines: 1, overflow: TextOverflow.ellipsis),
                        onTap: () => Navigator.of(context).pop(g.id),
                      ),
                  ],
                ),
              ),
            ],
          ),
        ),
      ),
    );
    if (to == null || !mounted) return;
    final name = _model.chatName(to) ?? '';
    try {
      final sent = await _resend(m, to);
      if (!mounted) return;
      if (to == widget.contactId && !_msgs.any((x) => x.seq == sent.seq)) setState(() => _msgs.add(_uploading(sent)));
      _snack(tr('Переслано: {name}', {'name': name}));
    } on MediaError catch (e) {
      _snack(e.message);
    } catch (e) {
      _snack(humanError(e));
    }
  }

  Future<Msg> _resend(Msg m, String to) async {
    final engine = _model.engine;
    final media = m.media;
    if (media == null) {
      return Msg.fromJson(await engine.call('send', {'contact': to, 'text': m.text}) as Map<String, dynamic>);
    }
    final bytes = await engine.media(widget.contactId, m.seq);
    if (bytes == null) throw MediaError(tr('Файл недоступен'));
    try {
      final Object? sent;
      switch (media.kind) {
        case MediaKind.photo:
          final p = await MediaPicker.decodePhoto(bytes);
          try {
            sent = await engine.sendMedia(
              {'contact': to, 'kind': 'photo', 'width': p.width, 'height': p.height, 'caption': m.text},
              p.data,
            );
          } finally {
            p.data.fillRange(0, p.data.length, 0);
          }
        case MediaKind.video:
          PickedMedia? cover;
          if (media.thumb.isNotEmpty) {
            try {
              cover = await MediaPicker.decodePhoto(media.thumb);
            } catch (_) {}
          }
          sent = await engine.sendMedia(
            {
              'contact': to,
              'kind': 'video',
              'width': media.width,
              'height': media.height,
              'duration_ms': media.durationMs,
              'caption': m.text,
              'thumb_width': cover?.width ?? 0,
              'thumb_height': cover?.height ?? 0,
            },
            bytes,
            cover?.data,
          );
        case MediaKind.file:
          sent = await engine.sendMedia({'contact': to, 'kind': 'file', 'name': media.name, 'caption': m.text}, bytes);
        case MediaKind.voice:
          sent = await engine.sendMedia({'contact': to, 'kind': 'voice', 'encoded': true, 'caption': m.text}, bytes);
      }
      return Msg.fromJson(sent as Map<String, dynamic>);
    } finally {
      bytes.fillRange(0, bytes.length, 0);
    }
  }

  Future<void> _attachMedia() async {
    if (_preparing) return;
    // Выбор и сжатие видео — до десятков секунд: показываем, что заняты.
    setState(() => _preparing = true);
    final PickedMedia? picked;
    try {
      picked = await MediaPicker.pick();
    } on MediaError catch (e) {
      _snack(e.message);
      return;
    } finally {
      if (mounted) setState(() => _preparing = false);
    }
    if (picked == null || !mounted) return;
    final caption = await confirmMedia(context, picked);
    if (caption == null || !mounted) return;
    setState(() => _preparing = true);
    try {
      final m = _uploading(
        Msg.fromJson(
          await _model.engine.sendMedia(
                {
                  'contact': widget.contactId,
                  'kind': picked.kind,
                  'width': picked.width,
                  'height': picked.height,
                  'duration_ms': picked.durationMs,
                  'caption': caption,
                  'thumb_width': picked.thumbWidth,
                  'thumb_height': picked.thumbHeight,
                },
                picked.data,
                picked.thumb,
              )
              as Map<String, dynamic>,
        ),
      );
      if (mounted && !_msgs.any((x) => x.seq == m.seq)) setState(() => _msgs.add(m));
    } catch (e) {
      _snack(humanError(e));
    } finally {
      picked.data.fillRange(0, picked.data.length, 0);
      if (mounted) setState(() => _preparing = false);
    }
  }

  Future<void> _older() async {
    if (_loading || !_hasMore) return;
    _loading = true;
    try {
      final page =
          (await _model.engine.call('messages', {
                'contact': widget.contactId,
                'limit': _page,
                if (_msgs.isNotEmpty) 'before': _msgs.first.seq,
              }) as List)
              .map((j) => _uploading(Msg.fromJson(j as Map<String, dynamic>)))
              .where((m) => !_msgs.any((x) => x.seq == m.seq))
              .toList();
      if (!mounted) return;
      setState(() {
        _msgs.insertAll(0, page);
        _hasMore = page.length == _page;
      });
    } finally {
      _loading = false;
    }
  }

  Future<void> _send() async {
    final text = _input.text.trim();
    if (text.isEmpty) return;
    final editing = _editing, reply = _replyTo;
    if (editing != null && text == editing.text) {
      _cancelCompose();
      return;
    }
    _input.clear();
    setState(() {
      _editing = null;
      _replyTo = null;
    });
    _focus.requestFocus();
    try {
      if (editing != null) {
        _replace(
          Msg.fromJson(
            await _model.engine.call('edit', {'contact': widget.contactId, 'seq': editing.seq, 'text': text})
                as Map<String, dynamic>,
          ),
        );
        return;
      }
      final m = Msg.fromJson(
        await _model.engine.call('send', {
              'contact': widget.contactId,
              'text': text,
              if (reply != null) 'reply_to': reply.seq,
            })
            as Map<String, dynamic>,
      );
      if (mounted && !_msgs.any((x) => x.seq == m.seq)) setState(() => _msgs.add(m));
    } catch (e) {
      _input.text = text;
      if (mounted) {
        setState(() {
          _editing = editing;
          _replyTo = reply;
        });
        ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(humanError(e))));
      }
    }
  }

  /// Закрыть полоску ответа или правки (крестик, Esc).
  void _cancelCompose() {
    if (_editing != null) _input.clear();
    setState(() {
      _editing = null;
      _replyTo = null;
    });
  }

  /// Полоска над полем ввода: на что отвечаем или что исправляем.
  Widget? _banner(String peer, Group? group) {
    final m = _editing ?? _replyTo;
    if (m == null) return null;
    final editing = _editing != null;
    final who = m.outgoing ? tr('Вы') : group?.nickOf(m.author) ?? peer;
    return _ComposeBanner(
      icon: editing ? Icons.edit_outlined : Icons.reply_rounded,
      title: editing ? tr('Изменение сообщения') : tr('Ответ: {name}', {'name': who}),
      text: _snippet(m),
      onClose: _cancelCompose,
    );
  }

  void _search() => Navigator.of(context).push(MaterialPageRoute(builder: (_) => SearchScreen(contactId: widget.contactId)));

  Future<void> _chooseTimer(int current, Group? group) async {
    if (group != null && !group.admin) {
      _snack(tr('Исчезающие сообщения в группе включает создатель'));
      return;
    }
    final picked = await showModalBottomSheet<int>(
      context: context,
      backgroundColor: Stone.graphite2,
      showDragHandle: true,
      builder: (context) => SafeArea(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Padding(
              padding: EdgeInsets.fromLTRB(24, 0, 24, 6),
              child: Text(tr('Исчезающие сообщения'), style: TextStyle(fontSize: 18, fontWeight: FontWeight.w600)),
            ),
            Padding(
              padding: EdgeInsets.fromLTRB(24, 0, 24, 10),
              child: Text(
                group != null
                    ? tr('Новые сообщения сотрутся у всех участников через выбранное время после получения. '
                          'Участники увидят, что вы сменили таймер.')
                    : tr('Новые сообщения сотрутся у обоих через выбранное время: ваши — после отправки, '
                'входящие — после получения. Собеседник увидит, что вы сменили таймер.'),
                style: TextStyle(color: Stone.muted, height: 1.4, fontSize: 13.5),
              ),
            ),
            for (final secs in timerChoices)
              ListTile(
                leading: Icon(secs == 0 ? Icons.timer_off_outlined : Icons.timer_outlined),
                title: Text(secs == 0 ? tr('Выключено') : timerLabel(secs)),
                trailing: secs == current ? const Icon(Icons.check, color: Stone.blue) : null,
                onTap: () => Navigator.of(context).pop(secs),
              ),
            const SizedBox(height: 8),
          ],
        ),
      ),
    );
    if (picked == null || picked == current || !mounted) return;
    try {
      final m = await _model.setTimer(widget.contactId, picked);
      if (mounted && !_msgs.any((x) => x.seq == m.seq)) setState(() => _msgs.add(m));
    } catch (e) {
      if (mounted) ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(humanError(e))));
    }
  }

  void _info() => Navigator.of(context).push(
    MaterialPageRoute(
      builder: (_) => _model.group(widget.contactId) != null
          ? GroupScreen(groupId: widget.contactId)
          : ContactScreen(contactId: widget.contactId),
    ),
  );

  @override
  Widget build(BuildContext context) {
    final model = OpalScope.of(context);
    final contact = model.contact(widget.contactId);
    final group = model.group(widget.contactId);
    if (contact == null && group == null) return const Scaffold();
    final name = contact?.name ?? group!.name;
    final timer = contact?.timer ?? group!.timer;
    final relays = model.relays[widget.contactId]?.length ?? 0;
    final screen = Scaffold(
      backgroundColor: Colors.transparent,
      appBar: AppBar(
        automaticallyImplyLeading: !widget.embedded,
        titleSpacing: widget.embedded ? 20 : 0,
        title: InkWell(
          onTap: _info,
          borderRadius: BorderRadius.circular(8),
          child: Padding(
            padding: const EdgeInsets.symmetric(vertical: 4),
            child: Row(
              children: [
                Avatar(name: name, size: 36, group: group != null),
                const SizedBox(width: 12),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        name,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: const TextStyle(fontSize: 16.5),
                      ),
                      Text(
                        model.net.luster != Luster.play
                            ? model.net.label.toLowerCase()
                            : group != null
                            ? _groupLine(group)
                            : relays == 0
                            ? tr('подключаемся к релеям…')
                            : tr('{route} · релеев на связи: {relays}', {'route': model.net.detail ?? 'Tor', 'relays': relays}),
                        style: const TextStyle(fontSize: 12, color: Stone.muted),
                      ),
                    ],
                  ),
                ),
              ],
            ),
          ),
        ),
        actions: [
          IconButton(tooltip: tr('Поиск в переписке'), icon: const Icon(Icons.search_rounded), onPressed: _search),
          _TimerButton(timer: timer, onTap: () => _chooseTimer(timer, group)),
          IconButton(
            tooltip: group != null ? tr('О группе') : tr('О контакте'),
            icon: Icon(group != null ? Icons.groups_2_outlined : Icons.verified_user_outlined),
            onPressed: _info,
          ),
          const SizedBox(width: 6),
        ],
      ),
      body: Column(
        children: [
          Expanded(
            child: _msgs.isEmpty
                ? Center(
                    child: Text(tr('Сообщений пока нет'), style: TextStyle(color: Stone.faint)),
                  )
                : ListView.builder(
                    controller: _scroll,
                    reverse: true,
                    padding: const EdgeInsets.fromLTRB(14, 12, 14, 12),
                    itemCount: _msgs.length,
                    itemBuilder: (context, i) {
                      final idx = _msgs.length - 1 - i;
                      final m = _msgs[idx];
                      final prev = idx > 0 ? _msgs[idx - 1] : null;
                      final newDay = prev == null || !_sameDay(prev.at, m.at);
                      return Column(
                        children: [
                          if (newDay) _DayChip(at: m.at),
                          if (m.isNotice)
                            _Notice(msg: m, group: group != null)
                          else
                            _Bubble(
                              msg: m,
                              peer: name,
                              group: group,
                              load: _load,
                              wav: _wav,
                              onMenu: _menu,
                              onReact: (m, emoji) => _react(m, m.myReaction == emoji ? '' : emoji),
                              tight: prev != null &&
                                  !newDay &&
                                  !prev.isNotice &&
                                  prev.outgoing == m.outgoing &&
                                  prev.author == m.author,
                            ),
                        ],
                      );
                    },
                  ),
          ),
          if (group != null && !group.active)
            _Closed(text: group.joining ? tr('Ждём, пока создатель добавит вас в группу') : tr('Вы больше не в этой группе'))
          else if (contact?.waiting ?? false)
            _Closed(
              text: tr('Собеседник ещё не отозвался на этом устройстве. Если у него старая версия Опала, '
              'пишите ему с главного устройства.'),
            )
          else
            _Composer(
              controller: _input,
              focus: _focus,
              onSend: _send,
              onAttach: _attach,
              // Голосовое — не во время правки своего сообщения.
              onMic: VoiceRecorder.available && _editing == null ? _micStart : null,
              onMicSend: _micSend,
              preparing: _preparing,
              banner: _banner(name, group),
              onCancel: _editing != null || _replyTo != null ? _cancelCompose : null,
            ),
        ],
      ),
    );
    // В двухпанельном окне фон общий — только притемняем область переписки.
    return widget.embedded
        ? ColoredBox(color: Stone.graphite0.withValues(alpha: .5), child: screen)
        : Backdrop(depth: Depth.deep, child: screen);
  }

  String _groupLine(Group g) {
    if (g.joining) return tr('ждём, пока создатель добавит вас');
    if (g.left) return tr('вы больше не в группе');
    final nicks = g.members.where((m) => !m.me).map((m) => m.nick).take(4).join(', ');
    return nicks.isEmpty ? tr('пока только вы') : tr('вы, {names}', {'names': nicks});
  }

  static bool _sameDay(int a, int b) {
    final x = DateTime.fromMillisecondsSinceEpoch(a * 1000);
    final y = DateTime.fromMillisecondsSinceEpoch(b * 1000);
    return x.year == y.year && x.month == y.month && x.day == y.day;
  }
}

class _DayChip extends StatelessWidget {
  const _DayChip({required this.at});
  final int at;

  @override
  Widget build(BuildContext context) {
    final s = shortTime(at);
    final label = s.contains(':') ? tr('сегодня') : s;
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 12),
      child: Text(label, style: const TextStyle(fontSize: 12, color: Stone.faint, letterSpacing: .6)),
    );
  }
}

/// Одна строка для цитаты и полоски ответа: текст или «Фото», имя файла.
String _snippet(Msg m) {
  final line = m.text.replaceAll('\n', ' ').trim();
  if (line.isNotEmpty) return line;
  final media = m.media;
  if (media == null) return '';
  return switch (media.kind) {
    MediaKind.photo => tr('Фото'),
    MediaKind.video => tr('Видео'),
    MediaKind.file => media.name.isEmpty ? tr('Файл') : media.name,
    MediaKind.voice => tr('Голосовое сообщение'),
  };
}

class _Bubble extends StatelessWidget {
  const _Bubble({
    required this.msg,
    required this.peer,
    required this.group,
    required this.load,
    required this.wav,
    required this.onMenu,
    required this.onReact,
    required this.tight,
  });
  final Msg msg;

  /// Имя собеседника — для цитаты из его сообщения.
  final String peer;

  /// В группе: по ней узнаём имена авторов.
  final Group? group;
  final MediaLoader load;
  final MediaLoader wav;
  final void Function(Msg) onMenu;
  final void Function(Msg, String) onReact;
  final bool tight;

  @override
  Widget build(BuildContext context) {
    final out = msg.outgoing;
    final r = const Radius.circular(16);
    final s = const Radius.circular(5);
    return Padding(
      padding: EdgeInsets.only(top: tight ? 3 : 10),
      child: Align(
        alignment: out ? Alignment.centerRight : Alignment.centerLeft,
        // Ширина пузыря — от области переписки, а не от всего окна (на компьютере слева список).
        child: LayoutBuilder(
          builder: (context, box) => ConstrainedBox(
            constraints: BoxConstraints(maxWidth: (box.maxWidth * .78).clamp(0, 560)),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: out ? CrossAxisAlignment.end : CrossAxisAlignment.start,
              children: [
            GestureDetector(
              onLongPress: () => onMenu(msg),
              onSecondaryTap: () => onMenu(msg),
              child: Container(
              padding: msg.media == null ? const EdgeInsets.fromLTRB(13, 9, 11, 7) : const EdgeInsets.all(4),
              decoration: BoxDecoration(
                color: out ? Stone.graphite3 : Stone.graphite2,
                border: out ? Border.all(color: Stone.blue.withValues(alpha: .22)) : null,
                borderRadius: BorderRadius.only(
                  topLeft: r,
                  topRight: r,
                  bottomLeft: out ? r : s,
                  bottomRight: out ? s : r,
                ),
              ),
              child: _withQuote(msg.media == null
                  ? Wrap(
                      alignment: WrapAlignment.end,
                      crossAxisAlignment: WrapCrossAlignment.end,
                      spacing: 10,
                      children: [
                        Text(msg.text, style: const TextStyle(fontSize: 15, height: 1.35)),
                        _meta(out),
                      ],
                    )
                  : Column(
                      mainAxisSize: MainAxisSize.min,
                      crossAxisAlignment: CrossAxisAlignment.end,
                      children: [
                        if (msg.media!.kind == MediaKind.file)
                          FileContent(msg: msg, load: load)
                        else if (msg.media!.kind == MediaKind.voice)
                          VoiceContent(msg: msg, wav: wav)
                        else
                          MediaContent(msg: msg, load: load, width: (box.maxWidth * .78).clamp(0, 300).toDouble()),
                        Padding(
                          padding: const EdgeInsets.fromLTRB(9, 2, 7, 3),
                          child: msg.text.isEmpty
                              ? _meta(out)
                              : Wrap(
                                  alignment: WrapAlignment.end,
                                  crossAxisAlignment: WrapCrossAlignment.end,
                                  spacing: 10,
                                  children: [
                                    Text(msg.text, style: const TextStyle(fontSize: 15, height: 1.35)),
                                    _meta(out),
                                  ],
                                ),
                        ),
                      ],
                    )),
              ),
            ),
            if (msg.reactions.isNotEmpty) _Reactions(msg: msg, onTap: (emoji) => onReact(msg, emoji)),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

/// Реакции под пузырём: эмодзи и сколько. Моя подсвечена; нажатие ставит или убирает свою.
class _Reactions extends StatelessWidget {
  const _Reactions({required this.msg, required this.onTap});
  final Msg msg;
  final void Function(String) onTap;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.only(top: 3),
    child: Wrap(
      spacing: 4,
      runSpacing: 4,
      children: [
        for (final r in msg.reactions)
          InkWell(
            borderRadius: BorderRadius.circular(12),
            onTap: () => onTap(r.emoji),
            child: Container(
              padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 2),
              decoration: BoxDecoration(
                color: r.mine ? Stone.blue.withValues(alpha: .22) : Stone.graphite2,
                borderRadius: BorderRadius.circular(12),
                border: Border.all(color: r.mine ? Stone.blue.withValues(alpha: .6) : Colors.white12),
              ),
              child: Text(r.count > 1 ? '${r.emoji} ${r.count}' : r.emoji, style: const TextStyle(fontSize: 13.5)),
            ),
          ),
      ],
    ),
  );
}

extension on _Bubble {
  /// Ответ: над содержимым — цитата исходного сообщения. В группе над входящим — имя автора.
  Widget _withQuote(Widget content) {
    final g = group;
    final author = g != null && !msg.outgoing && !tight
        ? Padding(
            padding: msg.media == null ? const EdgeInsets.only(bottom: 3) : const EdgeInsets.fromLTRB(9, 4, 9, 4),
            child: Text(
              g.nickOf(msg.author),
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: TextStyle(fontSize: 13, color: _tint(msg.author ?? ''), fontWeight: FontWeight.w600),
            ),
          )
        : null;
    final q = msg.reply;
    if (q == null) {
      if (author == null) return content;
      return Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.start, children: [author, content]);
    }
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        ?author,
        Padding(
          padding: msg.media == null ? const EdgeInsets.only(bottom: 6) : const EdgeInsets.fromLTRB(4, 4, 4, 6),
          child: Container(
            padding: const EdgeInsets.fromLTRB(9, 5, 10, 6),
            decoration: BoxDecoration(
              color: Colors.black.withValues(alpha: .18),
              borderRadius: BorderRadius.circular(8),
              border: const Border(left: BorderSide(color: Stone.blue, width: 3)),
            ),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  q.mine ? tr('Вы') : group?.nickOf(q.author) ?? peer,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: const TextStyle(fontSize: 12.5, color: Stone.blue, fontWeight: FontWeight.w600),
                ),
                Text(
                  q.text.isEmpty ? tr('Сообщение') : q.text,
                  maxLines: 3,
                  overflow: TextOverflow.ellipsis,
                  style: const TextStyle(fontSize: 13.5, color: Stone.muted, height: 1.3),
                ),
              ],
            ),
          ),
        ),
        content,
      ],
    );
  }

  Widget _meta(bool out) => Padding(
    padding: const EdgeInsets.only(top: 4),
    child: Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        if (msg.expiresAt > 0) ...[
          const Icon(Icons.timer_outlined, size: 11, color: Stone.faint),
          const SizedBox(width: 3),
        ],
        if (msg.edited) ...[
          Text(tr('изменено'), style: const TextStyle(fontSize: 11, color: Stone.faint)),
          const SizedBox(width: 5),
        ],
        Text(clock(msg.at), style: const TextStyle(fontSize: 11, color: Stone.faint)),
        if (out) ...[const SizedBox(width: 4), DeliveryIcon(state: msg.state, size: 13)],
      ],
    ),
  );
}

/// Служебная отметка посреди переписки: «Вы включили исчезающие сообщения: 1 день».
/// Цвет имени автора в группе: свой у каждого, по ключу.
Color _tint(String identity) => Stone.play[identity.codeUnits.fold<int>(0, (a, r) => a + r) % Stone.play.length];

/// Вместо поля ввода: в группе писать нельзя (ещё не добавили или уже вышел).
class _Closed extends StatelessWidget {
  const _Closed({required this.text});
  final String text;

  @override
  Widget build(BuildContext context) => SafeArea(
    top: false,
    child: Padding(
      padding: const EdgeInsets.fromLTRB(16, 12, 16, 16),
      child: Text(text, textAlign: TextAlign.center, style: const TextStyle(color: Stone.faint, fontSize: 13.5)),
    ),
  );
}

class _Notice extends StatelessWidget {
  const _Notice({required this.msg, required this.group});
  final Msg msg;
  final bool group;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.symmetric(vertical: 10),
    child: Center(
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
        decoration: BoxDecoration(color: Stone.graphite2.withValues(alpha: .8), borderRadius: BorderRadius.circular(20)),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            Icon(msg.timer == 0 ? Icons.timer_off_outlined : Icons.timer_outlined, size: 14, color: Stone.muted),
            const SizedBox(width: 6),
            Flexible(
              child: Text(
                '${msg.noticeIn(group: group)} · ${clock(msg.at)}',
                textAlign: TextAlign.center,
                style: const TextStyle(fontSize: 12.5, color: Stone.muted),
              ),
            ),
          ],
        ),
      ),
    ),
  );
}

/// Таймер в шапке: выключен — серый значок, включён — значок с меткой «1д».
class _TimerButton extends StatelessWidget {
  const _TimerButton({required this.timer, required this.onTap});
  final int timer;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final on = timer > 0;
    return Tooltip(
      message: on ? tr('Исчезающие сообщения: {timer}', {'timer': timerLabel(timer)}) : tr('Исчезающие сообщения'),
      child: InkWell(
        onTap: onTap,
        borderRadius: BorderRadius.circular(20),
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 8),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              Icon(on ? Icons.timer_outlined : Icons.timer_off_outlined, color: on ? Stone.blue : Stone.muted),
              if (on) ...[
                const SizedBox(width: 3),
                Text(timerShort(timer), style: const TextStyle(fontSize: 12.5, color: Stone.blue, fontWeight: FontWeight.w600)),
              ],
            ],
          ),
        ),
      ),
    );
  }
}

class _Composer extends StatelessWidget {
  const _Composer({
    required this.controller,
    required this.focus,
    required this.onSend,
    required this.onAttach,
    required this.preparing,
    required this.onMicSend,
    this.onMic,
    this.banner,
    this.onCancel,
  });
  final TextEditingController controller;
  final FocusNode focus;
  final VoidCallback onSend;
  final VoidCallback onAttach;
  final bool preparing;

  /// Начать голосовое (null — нельзя). Кнопка микрофона — вместо «Отправить», пока поле пустое.
  final VoidCallback? onMic;
  final VoidCallback onMicSend;

  /// Полоска ответа или правки над полем.
  final Widget? banner;

  /// Esc — закрыть полоску.
  final VoidCallback? onCancel;

  @override
  Widget build(BuildContext context) {
    final desktop = Platform.isWindows;
    return SafeArea(
      top: false,
      child: Container(
        padding: const EdgeInsets.fromLTRB(12, 8, 10, 10),
        decoration: const BoxDecoration(
          border: Border(top: BorderSide(color: Stone.line)),
        ),
        child: ListenableBuilder(
          listenable: VoiceRecorder.instance,
          builder: (context, _) => VoiceRecorder.instance.recording
              ? _RecordingBar(onSend: onMicSend)
              : Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            ?banner,
            Row(
              crossAxisAlignment: CrossAxisAlignment.end,
              children: [
                Padding(
                  padding: const EdgeInsets.only(bottom: 4),
                  child: preparing
                      ? const SizedBox(
                          width: 40,
                          height: 40,
                          child: Padding(padding: EdgeInsets.all(10), child: CircularProgressIndicator(strokeWidth: 2.4)),
                        )
                      : IconButton(
                          tooltip: tr('Вложение'),
                          icon: const Icon(Icons.attach_file_rounded, color: Stone.muted),
                          onPressed: onAttach,
                        ),
                ),
                const SizedBox(width: 2),
                Expanded(
                  child: Focus(
                    // На компьютере Enter отправляет, Shift+Enter — новая строка.
                    onKeyEvent: (_, e) {
                      if (e is KeyDownEvent) _tick(e);
                      if (e is KeyDownEvent && e.logicalKey == LogicalKeyboardKey.escape && onCancel != null) {
                        onCancel!();
                        return KeyEventResult.handled;
                      }
                      if (desktop &&
                          e is KeyDownEvent &&
                          e.logicalKey == LogicalKeyboardKey.enter &&
                          !HardwareKeyboard.instance.isShiftPressed) {
                        onSend();
                        return KeyEventResult.handled;
                      }
                      return KeyEventResult.ignored;
                    },
                    child: TextField(
                      enableIMEPersonalizedLearning: false,
                      controller: controller,
                      focusNode: focus,
                      autofocus: desktop,
                      minLines: 1,
                      maxLines: 6,
                      textCapitalization: TextCapitalization.sentences,
                      decoration: InputDecoration(hintText: tr('Сообщение')),
                    ),
                  ),
                ),
                const SizedBox(width: 8),
                ValueListenableBuilder<TextEditingValue>(
                  valueListenable: controller,
                  builder: (context, v, _) => onMic != null && v.text.trim().isEmpty
                      ? _RoundButton(icon: Icons.mic_rounded, tooltip: tr('Записать голосовое'), onTap: onMic!)
                      : _SendButton(onTap: onSend),
                ),
              ],
            ),
          ],
        ),
        ),
      ),
    );
  }
}

/// Идёт запись: красная точка, время, громкость, «Отмена» и «Отправить».
class _RecordingBar extends StatelessWidget {
  const _RecordingBar({required this.onSend});
  final VoidCallback onSend;

  @override
  Widget build(BuildContext context) {
    final r = VoiceRecorder.instance;
    final left = voiceMax - r.elapsed;
    return Row(
      children: [
        IconButton(
          tooltip: tr('Отменить запись'),
          icon: const Icon(Icons.delete_outline_rounded, color: Stone.muted),
          onPressed: r.cancel,
        ),
        const SizedBox(width: 6),
        Container(
          width: 10,
          height: 10,
          decoration: BoxDecoration(color: Colors.redAccent.withValues(alpha: .5 + .5 * r.level.clamp(0, 1)), shape: BoxShape.circle),
        ),
        const SizedBox(width: 10),
        Text(voiceClock(r.elapsed), style: const TextStyle(fontSize: 15, fontFeatures: [FontFeature.tabularFigures()])),
        const SizedBox(width: 14),
        Expanded(
          child: ClipRRect(
            borderRadius: BorderRadius.circular(3),
            child: LinearProgressIndicator(
              value: r.level.clamp(0, 1).toDouble(),
              minHeight: 4,
              backgroundColor: Stone.line,
              color: Stone.blue,
            ),
          ),
        ),
        const SizedBox(width: 10),
        if (left < const Duration(seconds: 30))
          Padding(
            padding: const EdgeInsets.only(right: 8),
            child: Text(tr('осталось {time}', {'time': voiceClock(left)}), style: const TextStyle(fontSize: 12.5, color: Stone.muted)),
          ),
        _SendButton(onTap: onSend),
      ],
    );
  }
}

/// Круглая кнопка того же размера, что «Отправить».
class _RoundButton extends StatelessWidget {
  const _RoundButton({required this.icon, required this.tooltip, required this.onTap});
  final IconData icon;
  final String tooltip;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) => Tooltip(
    message: tooltip,
    child: Material(
      shape: const CircleBorder(),
      clipBehavior: Clip.antiAlias,
      color: Stone.graphite3,
      child: InkWell(
        onTap: onTap,
        child: SizedBox(width: 48, height: 48, child: Icon(icon, color: Stone.blue)),
      ),
    ),
  );
}

class _ComposeBanner extends StatelessWidget {
  const _ComposeBanner({required this.icon, required this.title, required this.text, required this.onClose});
  final IconData icon;
  final String title;
  final String text;
  final VoidCallback onClose;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.fromLTRB(6, 0, 0, 8),
    child: Row(
      children: [
        Icon(icon, size: 20, color: Stone.blue),
        const SizedBox(width: 10),
        Container(width: 2.5, height: 34, color: Stone.blue),
        const SizedBox(width: 9),
        Expanded(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            mainAxisSize: MainAxisSize.min,
            children: [
              Text(title, maxLines: 1, overflow: TextOverflow.ellipsis, style: const TextStyle(fontSize: 13, color: Stone.blue, fontWeight: FontWeight.w600)),
              Text(text, maxLines: 1, overflow: TextOverflow.ellipsis, style: const TextStyle(fontSize: 13, color: Stone.muted)),
            ],
          ),
        ),
        IconButton(tooltip: tr('Отмена'), icon: const Icon(Icons.close_rounded, size: 20, color: Stone.muted), onPressed: onClose),
      ],
    ),
  );
}

class _SendButton extends StatelessWidget {
  const _SendButton({required this.onTap});
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) => Tooltip(
    message: tr('Отправить'),
    child: Material(
      shape: const CircleBorder(),
      clipBehavior: Clip.antiAlias,
      child: Ink(
        decoration: const BoxDecoration(gradient: Stone.gradient),
        child: InkWell(
          onTap: onTap,
          child: const SizedBox(width: 48, height: 48, child: Icon(Icons.arrow_upward_rounded, color: Stone.graphite0)),
        ),
      ),
    ),
  );
}

/// Стук камешка на нажатие: буквы и стирание — обычный, пробел и Enter — пониже.
/// Сочетания с Ctrl/Alt (копировать, вставить) не стучат.
void _tick(KeyDownEvent e) {
  final k = HardwareKeyboard.instance;
  if (k.isControlPressed || k.isAltPressed || k.isMetaPressed) return;
  final key = e.logicalKey;
  if (key == LogicalKeyboardKey.space || key == LogicalKeyboardKey.enter || key == LogicalKeyboardKey.numpadEnter) {
    Sounds.instance.key(space: true);
  } else if (key == LogicalKeyboardKey.backspace || key == LogicalKeyboardKey.delete || (e.character?.isNotEmpty ?? false)) {
    Sounds.instance.key();
  }
}
