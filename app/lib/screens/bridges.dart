// Свои мосты Tor: когда встроенные заблокированы (Россия, VPN, которые режут Tor).
//
// Строки мостов хранятся в зашифрованной базе Опала: адрес непубличного моста —
// секрет, по нему мост можно заблокировать.

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../backdrop.dart';
import '../model.dart';
import '../theme.dart';
import '../i18n.dart';

class BridgesScreen extends StatefulWidget {
  const BridgesScreen({super.key});

  @override
  State<BridgesScreen> createState() => _BridgesScreenState();
}

/// Страны, где Tor чаще всего блокируют (для выбора вручную).
const _countries = {
  'ru': 'Россия',
  'by': 'Беларусь',
  'kz': 'Казахстан',
  'uz': 'Узбекистан',
  'tm': 'Туркменистан',
  'ir': 'Иран',
  'cn': 'Китай',
  'tr': 'Турция',
  'us': 'США',
  'de': 'Германия',
};

String _countryName(String? c) => c == null ? tr('не определилась') : (_countries[c] == null ? c.toUpperCase() : tr(_countries[c]!));

class _BridgesScreenState extends State<BridgesScreen> {
  final _lines = TextEditingController();
  bool _loaded = false;
  bool _busy = false;
  String? _error;

  /// Мосты от Tor Project: сколько и когда получены, страна.
  Map<String, dynamic>? _auto;
  bool _fetching = false;

  /// Раздел «Свой мост» раскрыт (сразу — если свои мосты уже есть).
  bool _own = false;

  /// Обмен мостами с контактами и сколько мостов от них пришло.
  bool _share = true;
  int _friend = 0;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (!_loaded) {
      _loaded = true;
      _load();
    }
  }

  @override
  void dispose() {
    _lines.dispose();
    super.dispose();
  }

  Future<void> _load() async {
    try {
      final engine = OpalScope.read(context).engine;
      final list = await engine.call('bridges') as List;
      final auto = await engine.call('auto_bridges') as Map<String, dynamic>;
      final options = await engine.call('options') as Map<String, dynamic>;
      if (mounted) {
        setState(() {
          _lines.text = list.cast<String>().join('\n');
          _own = list.isNotEmpty;
          _auto = auto;
          _share = options['share_bridges'] as bool? ?? true;
          _friend = options['friend_bridges'] as int? ?? 0;
        });
      }
    } catch (e) {
      if (mounted) setState(() => _error = humanError(e));
    }
  }

  Future<void> _setShare(bool on) async {
    final engine = OpalScope.read(context).engine;
    try {
      await engine.call('set_options', {'share_bridges': on});
      if (mounted) {
        setState(() {
          _share = on;
          if (!on) _friend = 0;
        });
      }
    } catch (e) {
      if (mounted) setState(() => _error = humanError(e));
    }
  }

  Widget _friendSection() {
    final about = tr('Когда Опал подключён через мост от Tor Project, он раз в несколько дней передаёт его '
        'контактам в зашифрованном сообщении, а их мосты пробует сам — после всех остальных. '
        'Ваши свои мосты не передаются никогда. Учтите: тот, кто держит мост, видит IP подключившегося.');
    final count = tr('Сейчас от контактов: {n}', {'n': _friend});
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        SwitchListTile(
          contentPadding: EdgeInsets.zero,
          title: Text(tr('Мосты от контактов')),
          subtitle: Text(_friend > 0 ? '$about\n$count' : about, style: const TextStyle(height: 1.4)),
          isThreeLine: true,
          value: _share,
          onChanged: _setShare,
        ),
        const SizedBox(height: 16),
      ],
    );
  }

  Future<void> _setCountry(String? c) async {
    final engine = OpalScope.read(context).engine;
    try {
      await engine.call('set_bridge_country', {'country': c ?? ''});
      final auto = await engine.call('auto_bridges') as Map<String, dynamic>;
      if (!mounted) return;
      setState(() => _auto = auto);
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(content: Text(tr('Страна сохранена. Опал учтёт её со следующего запуска'))),
      );
    } catch (e) {
      if (mounted) setState(() => _error = humanError(e));
    }
  }

  Future<void> _fetch() async {
    setState(() {
      _fetching = true;
      _error = null;
    });
    final engine = OpalScope.read(context).engine;
    try {
      final n = await engine.call('refresh_bridges') as int;
      final auto = await engine.call('auto_bridges') as Map<String, dynamic>;
      if (!mounted) return;
      setState(() => _auto = auto);
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(
          content: Text(
            n == 0
                ? tr('Для этой страны Tor Project особых мостов не выдаёт — обычно хватает встроенных')
                : tr('Получено мостов: {n}. Если сейчас Опал на медленном мосту — перейдёт на новый сам', {'n': n}),
          ),
        ),
      );
    } catch (e) {
      if (mounted) setState(() => _error = humanError(e));
    } finally {
      if (mounted) setState(() => _fetching = false);
    }
  }

  Widget _autoSection() {
    final a = _auto;
    if (a == null) return const SizedBox.shrink();
    final at = a['at'] as int? ?? 0;
    final wt = a['webtunnel'] as int? ?? 0, o4 = a['obfs4'] as int? ?? 0;
    final device = a['country_device'] as String?;
    final chosen = a['country_chosen'] as String?;
    final date = at == 0 ? null : DateTime.fromMillisecondsSinceEpoch(at * 1000);
    final status = at == 0
        ? tr('Ещё не получал. Опал спросит сам, когда подключится через мост.')
        : wt + o4 == 0
        ? tr('Для этой страны особые мосты не понадобились ({day}.{month}).', {'day': date!.day, 'month': date.month.toString().padLeft(2, '0')})
        : tr('Есть свежие: WebTunnel — {wt}, obfs4 — {o4} (получены {day}.{month}). '
              'Опал пробует их раньше встроенных.', {'wt': wt, 'o4': o4, 'day': date!.day, 'month': date.month.toString().padLeft(2, '0')});
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text(tr('Обход блокировок'), style: TextStyle(fontWeight: FontWeight.w600)),
        const SizedBox(height: 6),
        Text(
          tr('Ничего настраивать не нужно. Опал сам выбирает путь: Tor напрямую или встроенные мосты '
          'Snowflake, meek и obfs4. А когда он подключён через мост, раз в несколько дней спрашивает '
          'у Tor Project мосты, которые сейчас работают в вашей стране, и сам переходит на более '
          'быстрый — как Tor Browser. Запрос идёт через Tor: сервис не видит, кто спрашивает.'),
          style: TextStyle(color: Stone.muted, height: 1.45),
        ),
        const SizedBox(height: 10),
        Text(status, style: const TextStyle(height: 1.45)),
        const SizedBox(height: 10),
        Row(
          children: [
            Text(tr('Страна: '), style: TextStyle(color: Stone.muted)),
            Expanded(
              child: DropdownButton<String>(
                isExpanded: true,
                value: chosen ?? '',
                dropdownColor: Stone.graphite2,
                items: [
                  DropdownMenuItem(value: '', child: Text(tr('как на устройстве — {country}', {'country': _countryName(device)}))),
                  for (final e in _countries.entries) DropdownMenuItem(value: e.key, child: Text(tr(e.value))),
                ],
                onChanged: (v) => _setCountry(v == null || v.isEmpty ? null : v),
              ),
            ),
          ],
        ),
        const SizedBox(height: 8),
        OutlinedButton.icon(
          onPressed: _fetching ? null : _fetch,
          icon: _fetching
              ? const SizedBox(width: 16, height: 16, child: CircularProgressIndicator(strokeWidth: 2))
              : const Icon(Icons.refresh_rounded),
          label: Text(_fetching ? tr('Спрашиваю у Tor Project…') : tr('Получить свежие мосты сейчас')),
        ),
        const SizedBox(height: 20),
      ],
    );
  }

  Future<void> _paste() async {
    final data = await Clipboard.getData(Clipboard.kTextPlain);
    final text = data?.text?.trim();
    if (text == null || text.isEmpty) return;
    final current = _lines.text.trim();
    _lines.text = current.isEmpty ? text : '$current\n$text';
  }

  Future<void> _save() async {
    setState(() {
      _busy = true;
      _error = null;
    });
    final model = OpalScope.read(context);
    final lines = _lines.text.split('\n').map((l) => l.trim()).where((l) => l.isNotEmpty).toList();
    try {
      final r = await model.engine.call('set_bridges', {'lines': lines}) as Map<String, dynamic>;
      if (!mounted) return;
      final restarted = r['restarted'] == true;
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(
          content: Text(
            lines.isEmpty
                ? tr('Свои мосты убраны')
                : restarted
                ? tr('Сохранено — подключаюсь через ваш мост')
                : tr('Сохранено. Мост пригодится при следующем подключении'),
          ),
        ),
      );
      Navigator.of(context).pop();
    } catch (e) {
      setState(() => _error = humanError(e));
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final model = OpalScope.of(context);
    final net = model.net;
    return Backdrop(
      child: Scaffold(
        backgroundColor: Colors.transparent,
        appBar: AppBar(title: Text(tr('Мосты'))),
        body: Center(
          child: SingleChildScrollView(
            padding: const EdgeInsets.all(24),
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 560),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Row(
                    children: [
                      StoneDot(luster: net.luster),
                      const SizedBox(width: 10),
                      Expanded(
                        child: Text(
                          '${net.label}${net.detail == null ? '' : ' · ${net.detail}'}',
                          style: const TextStyle(color: Stone.muted),
                        ),
                      ),
                    ],
                  ),
                  if (model.netHint == NetHint.vpn) ...[
                    const SizedBox(height: 12),
                    Text(NetHint.vpn.title, style: const TextStyle(fontWeight: FontWeight.w600)),
                    const SizedBox(height: 4),
                    Text(NetHint.vpn.text, style: const TextStyle(color: Stone.muted, height: 1.45)),
                  ],
                  const SizedBox(height: 20),
                  _autoSection(),
                  _friendSection(),
                  if (_error != null) ...[
                    Text(_error!, style: const TextStyle(color: Stone.danger)),
                    const SizedBox(height: 16),
                  ],
                  const Divider(height: 1),
                  InkWell(
                    onTap: () => setState(() => _own = !_own),
                    child: Padding(
                      padding: const EdgeInsets.symmetric(vertical: 14),
                      child: Row(
                        children: [
                          Expanded(
                            child: Text(tr('Свой мост — для продвинутых'), style: TextStyle(fontWeight: FontWeight.w600)),
                          ),
                          Icon(_own ? Icons.expand_less : Icons.expand_more, color: Stone.muted),
                        ],
                      ),
                    ),
                  ),
                  if (_own) ..._ownSection(),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }

  List<Widget> _ownSection() => [
    Text(
      tr('Нужен, только если не помогает ничего из встроенного. Мост — непубличный вход '
      'в сеть Tor; тот, что знаете только вы (например, от друга), блокируют реже всего. '
      'Опал пробует ваши мосты раньше всех остальных.'),
      style: TextStyle(color: Stone.muted, height: 1.45),
    ),
    const SizedBox(height: 18),
    TextField(
      enableIMEPersonalizedLearning: false,
      controller: _lines,
      minLines: 4,
      maxLines: 10,
      style: TextStyle(fontFamily: Stone.mono, fontSize: 12.5),
      decoration: InputDecoration(
        hintText: 'webtunnel [2001:db8::1]:443 … url=https://…\nobfs4 203.0.113.5:443 … cert=… iat-mode=0',
        suffixIcon: IconButton(tooltip: tr('Вставить'), icon: const Icon(Icons.content_paste), onPressed: _paste),
      ),
    ),
    const SizedBox(height: 6),
    Text(
      tr('По одному мосту на строку. Слово «Bridge» в начале можно оставить.'),
      style: TextStyle(color: Stone.faint, fontSize: 12.5),
    ),
    const SizedBox(height: 18),
    FilledButton(onPressed: _busy ? null : _save, child: Text(tr('Сохранить'))),
    const SizedBox(height: 28),
    Text(tr('Где взять мост'), style: TextStyle(fontWeight: FontWeight.w600)),
    const SizedBox(height: 10),
    _Way(
      icon: Icons.language,
      title: 'bridges.torproject.org',
      text:
          tr('Выберите тип «WebTunnel» — он выглядит как обычный сайт и проходит почти везде. '
          'Сайт попросит решить капчу.'),
    ),
    _Way(
      icon: Icons.send_outlined,
      title: 'Telegram: @GetBridgesBot',
      text: tr('Официальный бот Tor Project: напишите ему и следуйте подсказкам — пришлёт мосты.'),
    ),
    _Way(
      icon: Icons.mail_outline,
      title: 'bridges@torproject.org',
      text: tr('Письмо с адреса Gmail или Riseup — в ответ придут мосты.'),
    ),
    _Way(
      icon: Icons.people_outline,
      title: tr('От друга'),
      text: tr('Если у знакомого есть свой мост — это лучший вариант: о нём не знает никто.'),
    ),
  ];
}

class _Way extends StatelessWidget {
  const _Way({required this.icon, required this.title, required this.text});
  final IconData icon;
  final String title;
  final String text;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.only(bottom: 14),
    child: Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Icon(icon, size: 20, color: Stone.faint),
        const SizedBox(width: 12),
        Expanded(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              SelectableText(title),
              const SizedBox(height: 2),
              Text(text, style: const TextStyle(color: Stone.muted, fontSize: 13, height: 1.4)),
            ],
          ),
        ),
      ],
    ),
  );
}
