// Знакомство: создать приглашение (QR + ссылка) или принять чужое.

import 'dart:async';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:qr_flutter/qr_flutter.dart';

import '../backdrop.dart';
import '../model.dart';
import '../platform.dart';
import '../theme.dart';
import '../i18n.dart';

class InviteScreen extends StatefulWidget {
  const InviteScreen({super.key});

  @override
  State<InviteScreen> createState() => _InviteScreenState();
}

class _InviteScreenState extends State<InviteScreen> {
  final _name = TextEditingController();
  Map<String, dynamic>? _invite;
  StreamSubscription<Map<String, dynamic>>? _sub;
  bool _busy = false;
  String? _error;

  @override
  void dispose() {
    _sub?.cancel();
    _name.dispose();
    super.dispose();
  }

  Future<void> _create() async {
    final name = _name.text.trim();
    if (name.isEmpty) return setState(() => _error = tr('Как назовёте контакт? Имя видно только вам'));
    setState(() {
      _busy = true;
      _error = null;
    });
    final model = OpalScope.read(context);
    try {
      final invite = await model.engine.call('create_invite', {'name': name}) as Map<String, dynamic>;
      // Ответ на приглашение — контакт появляется под тем же идентификатором.
      _sub = model.events.listen((e) {
        if (e['type'] == 'contact_added' && e['contact'] == invite['id'] && mounted) {
          Navigator.of(context).pop(invite['id'] as String);
        }
      });
      setState(() => _invite = invite);
      unawaited(model.refresh());
    } catch (e) {
      setState(() => _error = humanError(e));
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final invite = _invite;
    return Backdrop(
      child: Scaffold(
        backgroundColor: Colors.transparent,

        appBar: AppBar(title: Text(tr('Пригласить'))),
        body: Center(
          child: SingleChildScrollView(
            padding: const EdgeInsets.all(24),
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 400),
              child: invite == null ? _ask() : _show(invite),
            ),
          ),
        ),
      ),
    );
  }

  Widget _ask() => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      Text(
        tr('Кого приглашаете? Имя увидите только вы — собеседнику оно не передаётся.'),
        style: TextStyle(color: Stone.muted, height: 1.4),
      ),
      const SizedBox(height: 16),
      TextField(
        enableIMEPersonalizedLearning: false,
        controller: _name,
        autofocus: true,
        textCapitalization: TextCapitalization.words,
        decoration: InputDecoration(hintText: tr('Имя, например «Аня»')),
        onSubmitted: (_) => _create(),
      ),
      if (_error != null) ...[const SizedBox(height: 10), Text(_error!, style: const TextStyle(color: Stone.danger))],
      const SizedBox(height: 18),
      FilledButton(onPressed: _busy ? null : _create, child: Text(tr('Создать приглашение'))),
    ],
  );

  Widget _show(Map<String, dynamic> invite) {
    final link = invite['link'] as String;
    final until = invite['expires_at'] as int;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Center(
          child: Container(
            padding: const EdgeInsets.all(14),
            decoration: BoxDecoration(
              color: Stone.milk,
              borderRadius: BorderRadius.circular(20),
              boxShadow: [BoxShadow(color: Stone.blue.withValues(alpha: .18), blurRadius: 40)],
            ),
            child: QrImageView(
              data: link,
              size: 260,
              backgroundColor: Stone.milk,
              eyeStyle: const QrEyeStyle(eyeShape: QrEyeShape.square, color: Stone.graphite0),
              dataModuleStyle: const QrDataModuleStyle(
                dataModuleShape: QrDataModuleShape.square,
                color: Stone.graphite0,
              ),
            ),
          ),
        ),
        const SizedBox(height: 20),
        Text(
          tr('Для «{name}»', {'name': invite['name']}),
          textAlign: TextAlign.center,
          style: const TextStyle(fontSize: 18, fontWeight: FontWeight.w600),
        ),
        const SizedBox(height: 6),
        Text(
          tr('Действует до {date} {time} и срабатывает один раз.', {'date': shortTime(until), 'time': clock(until)}),
          textAlign: TextAlign.center,
          style: const TextStyle(color: Stone.muted),
        ),
        const SizedBox(height: 20),
        Container(
          padding: const EdgeInsets.all(12),
          decoration: BoxDecoration(color: Stone.graphite2, borderRadius: BorderRadius.circular(12)),
          child: SelectableText(
            link,
            maxLines: 3,
            style: TextStyle(fontFamily: Stone.mono, fontSize: 12, color: Stone.muted),
          ),
        ),
        const SizedBox(height: 12),
        OutlinedButton.icon(
          icon: const Icon(Icons.copy, size: 18),
          label: Text(tr('Скопировать ссылку')),
          onPressed: () {
            Device.copySecret(link);
            ScaffoldMessenger.of(context).showSnackBar(
              SnackBar(content: Text(tr('Ссылка скопирована. Через минуту Опал уберёт её из буфера'))),
            );
          },
        ),
        const SizedBox(height: 20),
        Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Icon(Icons.visibility_outlined, size: 18, color: Stone.faint),
            SizedBox(width: 10),
            Expanded(
              child: Text(
                tr('Лучше всего показать QR при встрече. Ссылку передавайте только тому, кому доверяете: '
                'кто первым ответит на приглашение — тот и станет контактом.'),
                style: TextStyle(color: Stone.faint, fontSize: 13, height: 1.4),
              ),
            ),
          ],
        ),
        const SizedBox(height: 20),
        Row(
          mainAxisAlignment: MainAxisAlignment.center,
          children: [
            StoneDot(luster: Luster.milky, size: 8),
            SizedBox(width: 10),
            Text(tr('Ждём ответа…'), style: TextStyle(color: Stone.muted)),
          ],
        ),
      ],
    );
  }
}

class AcceptScreen extends StatefulWidget {
  const AcceptScreen({super.key});

  @override
  State<AcceptScreen> createState() => _AcceptScreenState();
}

class _AcceptScreenState extends State<AcceptScreen> {
  final _link = TextEditingController();
  final _name = TextEditingController();
  final _text = TextEditingController(text: tr('Привет! Это я.'));
  final _nameFocus = FocusNode();
  bool _busy = false;
  String? _error;

  @override
  void dispose() {
    _link.dispose();
    _name.dispose();
    _text.dispose();
    _nameFocus.dispose();
    super.dispose();
  }

  Future<void> _paste() async {
    final data = await Clipboard.getData(Clipboard.kTextPlain);
    if (data?.text != null) _link.text = data!.text!.trim();
  }

  Future<void> _scan() async {
    setState(() => _error = null);
    try {
      final text = (await Device.scanQr())?.trim();
      if (text == null || !mounted) return;
      if (!text.startsWith('opal://')) {
        return setState(() => _error = tr('Это не QR-приглашение Опала. Попросите показать код из «Пригласить»'));
      }
      _link.text = text;
      // Ссылка есть — дальше имя: его задаёте вы.
      if (_name.text.trim().isEmpty) _nameFocus.requestFocus();
    } on ScanError catch (e) {
      if (mounted) setState(() => _error = e.message);
    }
  }

  Future<void> _accept() async {
    final link = _link.text.trim();
    final name = _name.text.trim();
    final text = _text.text.trim();
    if (link.isEmpty) return setState(() => _error = tr('Вставьте ссылку-приглашение'));
    if (name.isEmpty) return setState(() => _error = tr('Как назовёте контакт? Имя видно только вам'));
    if (text.isEmpty) return setState(() => _error = tr('Напишите первое сообщение — оно и есть ответ на приглашение'));
    setState(() {
      _busy = true;
      _error = null;
    });
    final model = OpalScope.read(context);
    try {
      final r =
          await model.engine.call('accept_invite', {'link': link, 'name': name, 'text': text}) as Map<String, dynamic>;
      await model.refresh();
      if (!mounted) return;
      if (r['existing'] == true) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(content: Text(tr('Это приглашение уже принято — сообщение ушло в тот же чат'))),
        );
      }
      Navigator.of(context).pop(r['contact'] as String);
    } catch (e) {
      setState(() => _error = humanError(e));
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    return Backdrop(
      child: Scaffold(
        backgroundColor: Colors.transparent,

        appBar: AppBar(title: Text(tr('Принять приглашение'))),
        body: Center(
          child: SingleChildScrollView(
            padding: const EdgeInsets.all(24),
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 400),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  if (Device.canScanQr) ...[
                    FilledButton.icon(
                      icon: const Icon(Icons.qr_code_scanner),
                      label: Text(tr('Сканировать QR')),
                      onPressed: _busy ? null : _scan,
                    ),
                    const SizedBox(height: 10),
                    Text(
                      tr('или вставьте ссылку'),
                      textAlign: TextAlign.center,
                      style: TextStyle(color: Stone.faint, fontSize: 12.5),
                    ),
                    const SizedBox(height: 10),
                  ],
                  TextField(
                    enableIMEPersonalizedLearning: false,
                    controller: _link,
                    autofocus: !Device.canScanQr,
                    minLines: 2,
                    maxLines: 4,
                    style: TextStyle(fontFamily: Stone.mono, fontSize: 13),
                    decoration: InputDecoration(
                      hintText: 'opal://invite#…',
                      suffixIcon: IconButton(
                        tooltip: tr('Вставить'),
                        icon: const Icon(Icons.content_paste),
                        onPressed: _paste,
                      ),
                    ),
                  ),
                  const SizedBox(height: 12),
                  TextField(
                    enableIMEPersonalizedLearning: false,
                    controller: _name,
                    focusNode: _nameFocus,
                    textCapitalization: TextCapitalization.words,
                    decoration: InputDecoration(hintText: tr('Как назовёте контакт')),
                  ),
                  const SizedBox(height: 12),
                  TextField(
                    enableIMEPersonalizedLearning: false,
                    controller: _text,
                    minLines: 1,
                    maxLines: 4,
                    decoration: InputDecoration(hintText: tr('Первое сообщение')),
                  ),
                  const SizedBox(height: 8),
                  Text(
                    tr('Первое сообщение — это и есть ответ: по нему пригласивший узнает, что вы на связи.'),
                    style: TextStyle(color: Stone.faint, fontSize: 12.5, height: 1.4),
                  ),
                  if (_error != null) ...[
                    const SizedBox(height: 12),
                    Text(_error!, style: const TextStyle(color: Stone.danger)),
                  ],
                  const SizedBox(height: 18),
                  FilledButton(onPressed: _busy ? null : _accept, child: Text(tr('Ответить'))),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}
