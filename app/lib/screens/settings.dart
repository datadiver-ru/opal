// Настройки: PIN, уничтожение данных, о приложении.

import 'dart:io';

import 'package:material_ui/material_ui.dart';

import '../autolock.dart';
import '../backdrop.dart';
import '../background.dart';
import '../model.dart';
import '../platform.dart';
import '../sound.dart';
import 'bridges.dart';
import 'devices.dart';
import '../theme.dart';
import '../i18n.dart';

class SettingsScreen extends StatelessWidget {
  const SettingsScreen({super.key});

  @override
  Widget build(BuildContext context) {
    final model = OpalScope.of(context);
    final hasPin = model.storeKind == 2;
    return Backdrop(
      child: Scaffold(
        backgroundColor: Colors.transparent,

        appBar: AppBar(title: Text(tr('Настройки'))),
        body: Center(
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 520),
            child: ListView(
              padding: const EdgeInsets.symmetric(vertical: 8),
              children: [
                _Section(tr('ЗАЩИТА')),
                ListTile(
                  leading: const Icon(Icons.pin_outlined),
                  title: Text(hasPin ? tr('Сменить PIN') : tr('Поставить PIN')),
                  subtitle: Text(hasPin ? tr('или убрать его') : tr('сейчас переписка открывается без PIN')),
                  onTap: () => showDialog(
                    context: context,
                    builder: (_) => _PinDialog(model: model, hasPin: hasPin),
                  ),
                ),
                ListTile(
                  enabled: hasPin,
                  leading: const Icon(Icons.crisis_alert_outlined),
                  title: Text(tr('PIN под принуждением')),
                  subtitle: Text(
                    hasPin
                        ? tr('второй PIN: молча стирает всё и открывает пустой Опал')
                        : tr('сначала поставьте обычный PIN'),
                  ),
                  onTap: () => showDialog(context: context, builder: (_) => _DuressDialog(model: model)),
                ),
                ListenableBuilder(
                  listenable: AutoLock.instance,
                  builder: (context, _) => ListTile(
                    enabled: hasPin,
                    leading: const Icon(Icons.lock_clock_outlined),
                    title: Text(tr('Автоблокировка')),
                    subtitle: Text(
                      hasPin
                          ? AutoLock.instance.seconds == 0
                                ? tr('выключена')
                                : tr('{after} без дела — в окне и в свёрнутом', {'after': AutoLock.label(AutoLock.instance.seconds)})
                          : tr('сначала поставьте обычный PIN'),
                    ),
                    onTap: () => _chooseAutoLock(context),
                  ),
                ),
                ListTile(
                  leading: const Icon(Icons.timer_outlined),
                  title: Text(tr('Исчезающие в новых чатах')),
                  subtitle: Text(
                    model.newChatTimer == 0
                        ? tr('выключены — включите в чате, если нужно')
                        : tr('{timer} — ставится, когда собеседник ответит на ваше приглашение', {
                            'timer': timerLabel(model.newChatTimer),
                          }),
                  ),
                  onTap: () => _chooseNewChatTimer(context, model),
                ),
                if (Device.canDisguise)
                  ListTile(
                    leading: const Icon(Icons.theater_comedy_outlined),
                    title: Text(tr('Значок на экране')),
                    subtitle: Text(tr('Опал может выглядеть как «Калькулятор» или «Заметки»')),
                    onTap: () => showDialog(context: context, builder: (_) => const _DisguiseDialog()),
                  ),
                _Section(tr('УСТРОЙСТВА')),
                ListTile(
                  leading: const Icon(Icons.devices_outlined),
                  title: Text(tr('Мои устройства')),
                  subtitle: Text(
                    model.devices.removed
                        ? tr('это устройство отвязано')
                        : model.devices.list.length > 1
                        ? tr('устройств: {n}', {'n': model.devices.list.length})
                        : tr('Опал сразу на телефоне и компьютере'),
                  ),
                  trailing: const Icon(Icons.chevron_right),
                  onTap: () => Navigator.of(context).push(MaterialPageRoute<void>(builder: (_) => const DevicesScreen())),
                ),
                _Section(tr('СЕТЬ')),
                ListTile(
                  leading: StoneDot(luster: model.net.luster),
                  title: Text(model.net.label),
                  subtitle: Text(
                    model.net.detail == null
                        ? tr('Опал всегда выходит в сеть через Tor')
                        : tr('путь: {detail} · всегда через Tor', {'detail': model.net.detail}),
                  ),
                ),
                ListTile(
                  leading: const Icon(Icons.alt_route),
                  title: Text(tr('Мосты')),
                  subtitle: Text(tr('обход блокировок — работает сам')),
                  trailing: const Icon(Icons.chevron_right),
                  onTap: () => Navigator.of(context).push(MaterialPageRoute<void>(builder: (_) => const BridgesScreen())),
                ),
                SwitchListTile(
                  secondary: const Icon(Icons.blur_on),
                  title: Text(tr('Маскировочный трафик')),
                  subtitle: Text(
                    tr('Опал иногда шлёт собеседникам пустые сообщения, неотличимые от настоящих: '
                    'релей не видит, когда и сколько вы переписываетесь. Около 5 КБ в час на контакт'),
                  ),
                  isThreeLine: true,
                  value: model.cover,
                  onChanged: (v) => model.setCover(v),
                ),
                if (Background.available) ...[
                  _Section(tr('В ФОНЕ')),
                  ListenableBuilder(
                    listenable: Background.instance,
                    builder: (context, _) => SwitchListTile(
                      secondary: const Icon(Icons.sync),
                      title: Text(tr('Получать сообщения в фоне')),
                      subtitle: Text(
                        Platform.isWindows
                            ? tr('Закрытое окно прячется в трей (у часов), и Опал остаётся на связи. Выйти совсем — '
                                  'из меню значка. В уведомлениях нет ни текста, ни имён')
                            : tr('Опал остаётся на связи и с закрытым окном — будет тихое уведомление «Опал на связи». '
                                  'В уведомлениях о сообщениях нет текста, а на экране блокировки — и имени'),
                      ),
                      isThreeLine: true,
                      value: Background.instance.enabled,
                      onChanged: (v) => Background.instance.enabled = v,
                    ),
                  ),
                ],
                _Section(tr('ЗВУКИ')),
                ListenableBuilder(
                  listenable: Sounds.instance,
                  builder: (context, _) {
                    final s = Sounds.instance;
                    return Column(
                      children: [
                        SwitchListTile(
                          secondary: const Icon(Icons.notifications_none),
                          title: Text(tr('Входящие сообщения')),
                          subtitle: Text(tr('тихий перезвон камня, пока Опал открыт')),
                          value: s.incoming,
                          onChanged: (v) {
                            s.incoming = v;
                            if (v) s.preview(Cue.incoming);
                          },
                        ),
                        if (Sounds.typingAvailable)
                          SwitchListTile(
                            secondary: const Icon(Icons.keyboard_outlined),
                            title: Text(tr('Звук печати')),
                            subtitle: Text(tr('лёгкий стук камешков, когда пишете сообщение')),
                            value: s.typing,
                            onChanged: (v) {
                              s.typing = v;
                              if (v) s.preview(Cue.key2);
                            },
                          ),
                      ],
                    );
                  },
                ),
                _Section(tr('ЯЗЫК')),
                ListTile(
                  leading: const Icon(Icons.translate),
                  title: Text(tr('Язык интерфейса')),
                  subtitle: Text(
                    I18n.chosen == null
                        ? tr('как в системе — {lang}', {'lang': _langName(I18n.system)})
                        : _langName(I18n.chosen!),
                  ),
                  onTap: () => _chooseLang(context),
                ),
                _Section(tr('ДАННЫЕ')),
                ListTile(
                  leading: const Icon(Icons.heart_broken_outlined, color: Stone.danger),
                  title: Text(tr('Расколоть камень'), style: TextStyle(color: Stone.danger)),
                  subtitle: Text(tr('стереть все контакты, переписку и ключи с этого устройства')),
                  onTap: () => _wipe(context, model),
                ),
                _Section(tr('О ПРИЛОЖЕНИИ')),
                ListTile(
                  leading: _Stone(),
                  title: Text(tr('Опал 0.1')),
                  subtitle: Text(tr('Бесплатный и открытый, Apache-2.0. Без серверов, без аккаунтов, без рекламы.')),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }

  /// Название языка — на нём самом.
  static String _langName(Lang l) => switch (l) {
    Lang.ru => 'Русский', // i18n: нет
    Lang.en => 'English',
  };

  Future<void> _chooseLang(BuildContext context) async {
    final options = <(Lang?, String)>[(null, tr('Как в системе')), (Lang.ru, _langName(Lang.ru)), (Lang.en, _langName(Lang.en))];
    final picked = await showDialog<(Lang?,)>(
      context: context,
      builder: (d) => SimpleDialog(
        title: Text(tr('Язык интерфейса')),
        children: [
          for (final (lang, label) in options)
            ListTile(
              title: Text(label),
              trailing: lang == I18n.chosen ? const Icon(Icons.check, color: Stone.blue) : null,
              onTap: () => Navigator.pop(d, (lang,)),
            ),
        ],
      ),
    );
    if (picked == null || picked.$1 == I18n.chosen) return;
    I18n.choose(picked.$1);
    Background.instance.apply(); // подписи значка в трее — на новом языке
  }

  Future<void> _chooseNewChatTimer(BuildContext context, OpalModel model) async {
    final current = model.newChatTimer;
    final picked = await showDialog<int>(
      context: context,
      builder: (d) => SimpleDialog(
        title: Text(tr('Исчезающие в новых чатах')),
        children: [
          Padding(
            padding: EdgeInsets.fromLTRB(24, 0, 24, 8),
            child: Text(
              tr('Таймер ставит тот, кто приглашал, — сразу, как только собеседник ответит. '
              'Его видно обоим, и в чате его можно сменить в любой момент.'),
              style: TextStyle(color: Stone.muted, height: 1.4, fontSize: 13.5),
            ),
          ),
          for (final s in timerChoices)
            ListTile(
              title: Text(s == 0 ? tr('Выключено') : timerLabel(s)),
              trailing: s == current ? const Icon(Icons.check, color: Stone.blue) : null,
              onTap: () => Navigator.pop(d, s),
            ),
        ],
      ),
    );
    if (picked == null || picked == current) return;
    try {
      await model.setNewChatTimer(picked);
    } catch (e) {
      if (context.mounted) ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(humanError(e))));
    }
  }

  Future<void> _chooseAutoLock(BuildContext context) async {
    final current = AutoLock.instance.seconds;
    final picked = await showDialog<int>(
      context: context,
      builder: (d) => SimpleDialog(
        title: Text(tr('Автоблокировка')),
        children: [
          Padding(
            padding: EdgeInsets.fromLTRB(24, 0, 24, 8),
            child: Text(
              tr('Если Опалом не пользуются, он запрётся и попросит PIN. Пока он заперт, '
              'новые сообщения ждут на релеях и придут после входа.'),
              style: TextStyle(color: Stone.muted, height: 1.4, fontSize: 13.5),
            ),
          ),
          for (final s in AutoLock.choices)
            ListTile(
              title: Text(s == 0 ? tr('Выключена') : AutoLock.label(s)),
              trailing: s == current ? const Icon(Icons.check, color: Stone.blue) : null,
              onTap: () => Navigator.pop(d, s),
            ),
        ],
      ),
    );
    if (picked == null || picked == current) return;
    AutoLock.instance.seconds = picked;
  }

  Future<void> _wipe(BuildContext context, OpalModel model) async {
    final ok = await showDialog<bool>(
      context: context,
      builder: (d) => AlertDialog(
        title: Text(tr('Расколоть камень?')),
        content: Text(
          tr('Все контакты, переписка и ключи будут уничтожены на этом устройстве. '
          'Восстановить их нельзя — копий нигде нет. Собеседники вас больше не найдут, '
          'пока вы не обменяетесь новыми приглашениями.'),
        ),
        actions: [
          TextButton(onPressed: () => Navigator.pop(d, false), child: Text(tr('Отмена'))),
          TextButton(
            onPressed: () => Navigator.pop(d, true),
            child: Text(tr('Уничтожить всё'), style: TextStyle(color: Stone.danger)),
          ),
        ],
      ),
    );
    if (ok != true || !context.mounted) return;
    Navigator.of(context).popUntil((r) => r.isFirst);
    await model.wipe();
  }
}

/// Камень в «О приложении». Семь касаний подряд — и выходит Кира (пасхалка).
class _Stone extends StatefulWidget {
  const _Stone();

  @override
  State<_Stone> createState() => _StoneState();
}

class _StoneState extends State<_Stone> {
  final _taps = <DateTime>[];

  void _tap() {
    final now = DateTime.now();
    _taps
      ..add(now)
      ..removeWhere((t) => now.difference(t) > const Duration(seconds: 3));
    if (_taps.length >= 7) {
      _taps.clear();
      showKira(context);
    }
  }

  @override
  Widget build(BuildContext context) => GestureDetector(
    behavior: HitTestBehavior.opaque,
    onTap: _tap,
    child: const OpalMark(size: 32),
  );
}

class _Section extends StatelessWidget {
  const _Section(this.title);
  final String title;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.fromLTRB(20, 22, 20, 6),
    child: Text(title, style: const TextStyle(color: Stone.faint, fontSize: 12, letterSpacing: 1.2)),
  );
}

class _PinDialog extends StatefulWidget {
  const _PinDialog({required this.model, required this.hasPin});
  final OpalModel model;
  final bool hasPin;

  @override
  State<_PinDialog> createState() => _PinDialogState();
}

class _PinDialogState extends State<_PinDialog> {
  final _old = TextEditingController();
  final _new = TextEditingController();
  final _repeat = TextEditingController();
  String? _error;
  bool _busy = false;

  @override
  void dispose() {
    _old.dispose();
    _new.dispose();
    _repeat.dispose();
    super.dispose();
  }

  Future<void> _save({required bool remove}) async {
    final next = remove ? null : _new.text;
    if (!remove && next!.length < 4) return setState(() => _error = tr('PIN — хотя бы 4 знака'));
    if (!remove && next != _repeat.text) return setState(() => _error = tr('Новый PIN не совпадает'));
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      await widget.model.engine.call('change_pin', {'old': widget.hasPin ? _old.text : null, 'new': next});
      widget.model.pinChanged(hasPin: !remove);
      if (mounted) {
        Navigator.pop(context);
        ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(remove ? tr('PIN убран') : tr('PIN сохранён'))));
      }
    } catch (e) {
      setState(() => _error = humanError(e));
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Widget _field(TextEditingController c, String hint, {bool autofocus = false}) => Padding(
    padding: const EdgeInsets.only(bottom: 10),
    child: TextField(
      enableIMEPersonalizedLearning: false,
      controller: c,
      autofocus: autofocus,
      obscureText: true,
      enableSuggestions: false,
      autocorrect: false,
      decoration: InputDecoration(hintText: hint),
    ),
  );

  @override
  Widget build(BuildContext context) {
    return AlertDialog(
      title: Text(widget.hasPin ? tr('Сменить PIN') : tr('Поставить PIN')),
      content: SizedBox(
        width: 340,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            if (widget.hasPin) _field(_old, tr('Текущий PIN'), autofocus: true),
            _field(_new, tr('Новый PIN'), autofocus: !widget.hasPin),
            _field(_repeat, tr('Новый PIN ещё раз')),
            if (_error != null) Text(_error!, style: const TextStyle(color: Stone.danger)),
          ],
        ),
      ),
      actions: [
        if (widget.hasPin)
          TextButton(onPressed: _busy ? null : () => _save(remove: true), child: Text(tr('Убрать PIN'))),
        TextButton(onPressed: () => Navigator.pop(context), child: Text(tr('Отмена'))),
        TextButton(onPressed: _busy ? null : () => _save(remove: false), child: Text(tr('Сохранить'))),
      ],
    );
  }
}

class _DuressDialog extends StatefulWidget {
  const _DuressDialog({required this.model});
  final OpalModel model;

  @override
  State<_DuressDialog> createState() => _DuressDialogState();
}

class _DuressDialogState extends State<_DuressDialog> {
  final _pin = TextEditingController();
  final _duress = TextEditingController();
  final _repeat = TextEditingController();
  String? _error;
  bool _busy = false;

  @override
  void dispose() {
    _pin.dispose();
    _duress.dispose();
    _repeat.dispose();
    super.dispose();
  }

  Future<void> _save({required bool remove}) async {
    final duress = remove ? null : _duress.text;
    if (_pin.text.isEmpty) return setState(() => _error = tr('Введите обычный PIN'));
    if (!remove && duress!.length < 4) return setState(() => _error = tr('PIN — хотя бы 4 знака'));
    if (!remove && duress != _repeat.text) return setState(() => _error = tr('PIN под принуждением не совпадает'));
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      await widget.model.engine.call('set_duress', {'pin': _pin.text, 'duress': duress});
      if (mounted) {
        Navigator.pop(context);
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(content: Text(remove ? tr('PIN под принуждением убран') : tr('PIN под принуждением сохранён'))),
        );
      }
    } catch (e) {
      setState(() => _error = humanError(e));
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Widget _field(TextEditingController c, String hint, {bool autofocus = false}) => Padding(
    padding: const EdgeInsets.only(bottom: 10),
    child: TextField(
      enableIMEPersonalizedLearning: false,
      controller: c,
      autofocus: autofocus,
      obscureText: true,
      enableSuggestions: false,
      autocorrect: false,
      keyboardType: TextInputType.visiblePassword,
      decoration: InputDecoration(hintText: hint),
    ),
  );

  @override
  Widget build(BuildContext context) {
    return AlertDialog(
      title: Text(tr('PIN под принуждением')),
      content: SizedBox(
        width: 360,
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Text(
                tr('Если вас заставят открыть Опал, введите этот PIN вместо обычного. Опал молча '
                'расколет камень — сотрёт все контакты, переписку и ключи — и откроется пустым, '
                'будто им ещё не пользовались. Дальше он будет открываться этим PIN.\n\n'
                'Вернуть стёртое нельзя. По файлам Опала не понять, задан ли такой PIN.'),
                style: TextStyle(color: Stone.muted, height: 1.4, fontSize: 13.5),
              ),
              const SizedBox(height: 14),
              _field(_pin, tr('Обычный PIN'), autofocus: true),
              _field(_duress, tr('PIN под принуждением')),
              _field(_repeat, tr('PIN под принуждением ещё раз')),
              if (_error != null) Text(_error!, style: const TextStyle(color: Stone.danger)),
            ],
          ),
        ),
      ),
      actions: [
        TextButton(onPressed: _busy ? null : () => _save(remove: true), child: Text(tr('Убрать'))),
        TextButton(onPressed: () => Navigator.pop(context), child: Text(tr('Отмена'))),
        TextButton(onPressed: _busy ? null : () => _save(remove: false), child: Text(tr('Сохранить'))),
      ],
    );
  }
}

class _DisguiseDialog extends StatefulWidget {
  const _DisguiseDialog();

  @override
  State<_DisguiseDialog> createState() => _DisguiseDialogState();
}

class _DisguiseDialogState extends State<_DisguiseDialog> {
  static const _kinds = [
    ('opal', 'Опал', Icons.diamond_outlined),
    ('calc', 'Калькулятор', Icons.calculate_outlined),
    ('notes', 'Заметки', Icons.description_outlined),
  ];
  String? _current;

  @override
  void initState() {
    super.initState();
    Device.disguise().then((k) {
      if (mounted) setState(() => _current = k);
    });
  }

  Future<void> _pick(String kind) async {
    if (kind == _current) return;
    try {
      await Device.setDisguise(kind);
      if (!mounted) return;
      setState(() => _current = kind);
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(content: Text(tr('Значок сменится через несколько секунд'))),
      );
    } catch (e) {
      if (mounted) ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(tr('Не получилось: {e}', {'e': e}))));
    }
  }

  @override
  Widget build(BuildContext context) {
    return AlertDialog(
      title: Text(tr('Значок на экране')),
      content: SizedBox(
        width: 360,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            for (final (kind, label, icon) in _kinds)
              ListTile(
                contentPadding: EdgeInsets.zero,
                leading: Icon(icon),
                title: Text(tr(label)),
                trailing: kind == _current ? const Icon(Icons.check, color: Stone.blue) : null,
                onTap: _current == null ? null : () => _pick(kind),
              ),
            const SizedBox(height: 8),
            Text(
              tr('Меняются значок и подпись на домашнем экране и в недавних приложениях, '
              'а под маскировкой уведомления пишут «Новое уведомление» без имён. '
              'В настройках телефона (список приложений) Опал всё равно виден под своим именем — '
              'так устроен Android.'),
              style: TextStyle(color: Stone.faint, fontSize: 12.5, height: 1.4),
            ),
          ],
        ),
      ),
      actions: [TextButton(onPressed: () => Navigator.pop(context), child: Text(tr('Готово')))],
    );
  }
}
