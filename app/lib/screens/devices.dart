// Мои устройства: список, привязка нового (QR или ссылка), отвязка.
//
// Главное устройство — то, где камень создан. Оно привязывает и отвязывает
// остальные, приглашает новых людей и создаёт группы. Связанные читают и пишут
// во всех чатах. Переписка до привязки на новое устройство не переносится.

import 'dart:async';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:qr_flutter/qr_flutter.dart';

import '../backdrop.dart';
import '../i18n.dart';
import '../model.dart';
import '../platform.dart';
import '../theme.dart';

class DevicesScreen extends StatelessWidget {
  const DevicesScreen({super.key});

  Future<void> _unlink(BuildContext context, MyDevice d) async {
    final name = d.name.isEmpty ? tr('без имени') : d.name;
    final ok = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text(tr('Отвязать «{name}»?', {'name': name})),
        content: Text(
          tr('Устройство перестанет получать сообщения — и ваши, и собеседников. Переписка, которая уже на нём, '
          'останется там: если его украли, расколите на нём камень, когда сможете.'),
        ),
        actions: [
          TextButton(onPressed: () => Navigator.pop(context, false), child: Text(tr('Отмена'))),
          TextButton(
            onPressed: () => Navigator.pop(context, true),
            child: Text(tr('Отвязать'), style: const TextStyle(color: Stone.danger)),
          ),
        ],
      ),
    );
    if (ok != true || !context.mounted) return;
    try {
      await OpalScope.read(context).unlinkDevice(d.identity);
    } catch (e) {
      if (context.mounted) ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(humanError(e))));
    }
  }

  @override
  Widget build(BuildContext context) {
    final model = OpalScope.of(context);
    final info = model.devices;
    final fresh = model.contacts.isEmpty && model.groups.isEmpty && model.pending.isEmpty && info.list.length <= 1;
    final main = info.list.where((d) => d.main).firstOrNull;
    return Backdrop(
      child: Scaffold(
        backgroundColor: Colors.transparent,
        appBar: AppBar(title: Text(tr('Устройства'))),
        body: Center(
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 520),
            child: ListView(
              padding: const EdgeInsets.all(20),
              children: [
                if (info.removed)
                  _Note(
                    icon: Icons.link_off,
                    danger: true,
                    text: tr('Это устройство отвязали на главном. Новые сообщения сюда больше не придут. '
                    'Если оно вам больше не нужно, расколите камень в настройках.'),
                  )
                else if (!info.main)
                  _Note(
                    icon: Icons.star_outline,
                    text: tr('Главное устройство — «{name}». Приглашать людей, создавать группы и привязывать '
                    'устройства можно только на нём.', {'name': (main?.name.isEmpty ?? true) ? tr('без имени') : main!.name}),
                  )
                else
                  Text(
                    tr('Опал может быть сразу на телефоне и компьютере (до пяти устройств). Это устройство — '
                    'главное. Переписка, которая была до привязки, на новое устройство не переносится.'),
                    style: TextStyle(color: Stone.muted, height: 1.45),
                  ),
                const SizedBox(height: 18),
                for (final d in info.list)
                  ListTile(
                    contentPadding: EdgeInsets.zero,
                    leading: Icon(d.main ? Icons.smartphone : Icons.laptop_outlined),
                    title: Text(d.name.isEmpty ? tr('без имени') : d.name),
                    subtitle: Text(
                      [
                        if (d.self) tr('это устройство'),
                        if (d.main) tr('главное'),
                        if (!d.self && d.addedAt > 0) tr('привязано {date}', {'date': onDay(d.addedAt)}),
                      ].join(' · '),
                      style: const TextStyle(color: Stone.faint, fontSize: 12.5),
                    ),
                    trailing: info.main && !d.self && !info.removed
                        ? IconButton(
                            tooltip: tr('Отвязать'),
                            icon: const Icon(Icons.link_off, color: Stone.danger),
                            onPressed: () => _unlink(context, d),
                          )
                        : null,
                  ),
                const SizedBox(height: 18),
                if (info.main && !info.removed && info.list.length < 5)
                  FilledButton.icon(
                    icon: const Icon(Icons.add_link),
                    label: Text(tr('Привязать устройство')),
                    onPressed: () => Navigator.of(context).push(MaterialPageRoute<void>(builder: (_) => const LinkDeviceScreen())),
                  ),
                if (fresh) ...[
                  const SizedBox(height: 12),
                  OutlinedButton.icon(
                    icon: const Icon(Icons.qr_code_2),
                    label: Text(tr('Это новое устройство — привязать к главному')),
                    onPressed: () => Navigator.of(context).push(MaterialPageRoute<void>(builder: (_) => const ShowLinkScreen())),
                  ),
                ],
              ],
            ),
          ),
        ),
      ),
    );
  }
}

class _Note extends StatelessWidget {
  const _Note({required this.icon, required this.text, this.danger = false});
  final IconData icon;
  final String text;
  final bool danger;

  @override
  Widget build(BuildContext context) => Container(
    padding: const EdgeInsets.all(14),
    decoration: BoxDecoration(
      color: Stone.graphite2,
      borderRadius: BorderRadius.circular(14),
      border: Border.all(color: danger ? Stone.danger.withValues(alpha: .5) : Stone.line),
    ),
    child: Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Icon(icon, size: 20, color: danger ? Stone.danger : Stone.blue),
        const SizedBox(width: 12),
        Expanded(child: Text(text, style: const TextStyle(height: 1.45))),
      ],
    ),
  );
}

/// Новое устройство: QR и ссылка для главного. Живёт 10 минут.
class ShowLinkScreen extends StatefulWidget {
  const ShowLinkScreen({super.key});

  @override
  State<ShowLinkScreen> createState() => _ShowLinkScreenState();
}

class _ShowLinkScreenState extends State<ShowLinkScreen> {
  String? _link;
  String? _error;
  StreamSubscription<Map<String, dynamic>>? _sub;

  @override
  void initState() {
    super.initState();
    unawaited(_make());
  }

  @override
  void dispose() {
    _sub?.cancel();
    super.dispose();
  }

  Future<void> _make() async {
    final model = OpalScope.read(context);
    try {
      final link = await model.deviceLink();
      _sub = model.events.listen((e) {
        if (e['type'] == 'devices_changed' && mounted) {
          ScaffoldMessenger.of(context).showSnackBar(
            SnackBar(content: Text(tr('Привязано. Контакты появятся, когда собеседники отзовутся'))),
          );
          Navigator.of(context).popUntil((r) => r.isFirst);
        }
      });
      setState(() => _link = link);
    } catch (e) {
      setState(() => _error = humanError(e));
    }
  }

  @override
  Widget build(BuildContext context) {
    final link = _link;
    return Backdrop(
      child: Scaffold(
        backgroundColor: Colors.transparent,
        appBar: AppBar(title: Text(tr('Привязать к главному'))),
        body: Center(
          child: SingleChildScrollView(
            padding: const EdgeInsets.all(24),
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 400),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  if (_error != null) Text(_error!, style: const TextStyle(color: Stone.danger)),
                  if (link == null && _error == null) const Center(child: CircularProgressIndicator()),
                  if (link != null) ...[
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
                          size: 240,
                          backgroundColor: Stone.milk,
                          eyeStyle: const QrEyeStyle(eyeShape: QrEyeShape.square, color: Stone.graphite0),
                          dataModuleStyle: const QrDataModuleStyle(
                            dataModuleShape: QrDataModuleShape.square,
                            color: Stone.graphite0,
                          ),
                        ),
                      ),
                    ),
                    const SizedBox(height: 18),
                    Text(
                      tr('На главном устройстве откройте «Настройки → Устройства → Привязать устройство» и отсканируйте код '
                      'или вставьте ссылку. Код действует 10 минут.'),
                      textAlign: TextAlign.center,
                      style: TextStyle(color: Stone.muted, height: 1.45),
                    ),
                    const SizedBox(height: 16),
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
                    const SizedBox(height: 18),
                    Row(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Icon(Icons.visibility_outlined, size: 18, color: Stone.faint),
                        const SizedBox(width: 10),
                        Expanded(
                          child: Text(
                            tr('Кто примет этот код, получит все ваши переписки с этого момента. Не показывайте его никому, '
                            'кроме своего главного устройства.'),
                            style: TextStyle(color: Stone.faint, fontSize: 13, height: 1.4),
                          ),
                        ),
                      ],
                    ),
                    const SizedBox(height: 18),
                    Row(
                      mainAxisAlignment: MainAxisAlignment.center,
                      children: [
                        StoneDot(luster: Luster.milky, size: 8),
                        const SizedBox(width: 10),
                        Text(tr('Ждём главное устройство…'), style: TextStyle(color: Stone.muted)),
                      ],
                    ),
                  ],
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// Главное: принять ссылку нового устройства.
class LinkDeviceScreen extends StatefulWidget {
  const LinkDeviceScreen({super.key});

  @override
  State<LinkDeviceScreen> createState() => _LinkDeviceScreenState();
}

class _LinkDeviceScreenState extends State<LinkDeviceScreen> {
  final _link = TextEditingController();
  final _name = TextEditingController();
  final _nameFocus = FocusNode();
  bool _busy = false;
  String? _error;

  @override
  void dispose() {
    _link.dispose();
    _name.dispose();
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
      if (!text.startsWith('opal://link#')) {
        return setState(() => _error = tr('Это не код привязки. Его показывает новое устройство в «Устройствах»'));
      }
      _link.text = text;
      if (_name.text.trim().isEmpty) _nameFocus.requestFocus();
    } on ScanError catch (e) {
      if (mounted) setState(() => _error = e.message);
    }
  }

  Future<void> _go() async {
    final link = _link.text.trim();
    final name = _name.text.trim();
    if (link.isEmpty) return setState(() => _error = tr('Вставьте ссылку с нового устройства'));
    if (!link.startsWith('opal://link#')) {
      return setState(() => _error = tr('Это не код привязки. Его показывает новое устройство в «Устройствах»'));
    }
    if (name.isEmpty) return setState(() => _error = tr('Как назвать устройство? Например, «Ноутбук»'));
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      await OpalScope.read(context).linkDevice(link, name);
      if (!mounted) return;
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(content: Text(tr('«{name}» привязано. Контакты и группы переедут туда сами', {'name': name}))),
      );
      Navigator.of(context).pop();
    } catch (e) {
      if (mounted) setState(() => _error = humanError(e));
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    return Backdrop(
      child: Scaffold(
        backgroundColor: Colors.transparent,
        appBar: AppBar(title: Text(tr('Привязать устройство'))),
        body: Center(
          child: SingleChildScrollView(
            padding: const EdgeInsets.all(24),
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 400),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Text(
                    tr('На новом устройстве откройте «Настройки → Устройства» и нажмите «Это новое устройство». '
                    'Появится код — отсканируйте его или вставьте ссылку.'),
                    style: TextStyle(color: Stone.muted, height: 1.45),
                  ),
                  const SizedBox(height: 18),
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
                      hintText: 'opal://link#…',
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
                    textCapitalization: TextCapitalization.sentences,
                    decoration: InputDecoration(hintText: tr('Название, например «Ноутбук»')),
                    onSubmitted: (_) => _go(),
                  ),
                  if (_error != null) ...[
                    const SizedBox(height: 12),
                    Text(_error!, style: const TextStyle(color: Stone.danger)),
                  ],
                  const SizedBox(height: 18),
                  FilledButton(onPressed: _busy ? null : _go, child: Text(tr('Привязать'))),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}
