// Ворота: первое знакомство, придумывание PIN, разблокировка.

import 'package:material_ui/material_ui.dart';

import '../backdrop.dart';
import '../model.dart';
import '../theme.dart';
import '../i18n.dart';

class Gate extends StatefulWidget {
  const Gate({super.key});

  @override
  State<Gate> createState() => _GateState();
}

enum _Step { welcome, newPin, unlock, opening }

class _GateState extends State<Gate> {
  late _Step _step;
  final _pin = TextEditingController();
  final _repeat = TextEditingController();
  String? _error;

  @override
  void initState() {
    super.initState();
    final kind = OpalScope.read(context).storeKind;
    _step = switch (kind) {
      0 => _Step.welcome,
      2 => _Step.unlock,
      _ => _Step.opening,
    };
    // Хранилище без PIN открываем сразу.
    if (kind == 1) WidgetsBinding.instance.addPostFrameCallback((_) => _open(null, create: false));
  }

  @override
  void dispose() {
    _pin.dispose();
    _repeat.dispose();
    super.dispose();
  }

  Future<void> _open(String? pin, {required bool create}) async {
    final back = _step;
    setState(() {
      _step = _Step.opening;
      _error = null;
    });
    try {
      await OpalScope.read(context).unlock(pin: pin, create: create);
    } catch (e) {
      if (!mounted) return;
      setState(() {
        _step = back == _Step.opening ? _Step.unlock : back;
        _error = humanError(e);
        _pin.clear();
      });
    }
  }

  void _createWithPin() {
    final pin = _pin.text;
    if (pin.length < 4) return setState(() => _error = tr('PIN — хотя бы 4 знака'));
    if (pin != _repeat.text) return setState(() => _error = tr('PIN не совпадает'));
    _open(pin, create: true);
  }

  Future<void> _createWithoutPin() async {
    final ok = await showDialog<bool>(
      context: context,
      builder: (c) => AlertDialog(
        title: Text(tr('Без PIN?')),
        content: Text(
          tr('Тогда любой, кто откроет этот компьютер или телефон под вашей учётной записью, '
          'увидит переписку. PIN можно поставить позже в настройках.'),
        ),
        actions: [
          TextButton(onPressed: () => Navigator.pop(c, false), child: Text(tr('Назад'))),
          TextButton(onPressed: () => Navigator.pop(c, true), child: Text(tr('Да, без PIN'))),
        ],
      ),
    );
    if (ok == true) _open(null, create: true);
  }

  @override
  Widget build(BuildContext context) {
    return Backdrop(
      depth: Depth.open,
      child: Scaffold(
        backgroundColor: Colors.transparent,
        body: SafeArea(
          child: Center(
            child: SingleChildScrollView(
              padding: const EdgeInsets.all(24),
              child: ConstrainedBox(
                constraints: const BoxConstraints(maxWidth: 380),
                child: AnimatedSize(
                  duration: const Duration(milliseconds: 200),
                  child: switch (_step) {
                    _Step.welcome => _welcome(),
                    _Step.newPin => _newPin(),
                    _Step.unlock => _unlock(),
                    _Step.opening => _opening(),
                  },
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }

  Widget _header(String title, [String? subtitle]) => Column(
    children: [
      const OpalMark(size: 112),
      const SizedBox(height: 20),
      Text(title, style: const TextStyle(fontSize: 28, fontWeight: FontWeight.w600, letterSpacing: .5)),
      if (subtitle != null) ...[
        const SizedBox(height: 8),
        Text(
          subtitle,
          textAlign: TextAlign.center,
          style: const TextStyle(color: Stone.muted, height: 1.4),
        ),
      ],
      const SizedBox(height: 28),
    ],
  );

  Widget _welcome() => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      _header(tr('Опал'), tr('Переписка, которая не оставляет следов')),
      _Point(
        icon: Icons.person_off_outlined,
        text: tr('Без телефона, почты и аккаунта. Контакты — только по личному приглашению.'),
      ),
      _Point(
        icon: Icons.shield_outlined,
        text: tr('Сообщения шифруются на устройстве и идут через Tor. Своих серверов у Опала нет.'),
      ),
      _Point(
        icon: Icons.info_outline,
        text: tr('Честно: от того, кто держит в руках ваш разблокированный телефон, Опал не защитит.'),
      ),
      const SizedBox(height: 24),
      FilledButton(onPressed: () => setState(() => _step = _Step.newPin), child: Text(tr('Начать'))),
    ],
  );

  Widget _newPin() => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      _header(tr('Придумайте PIN'), tr('Им открывается переписка. Забудете — восстановить нельзя: копий нигде нет.')),
      _PinField(controller: _pin, hint: 'PIN', autofocus: true, onSubmit: (_) => FocusScope.of(context).nextFocus()),
      const SizedBox(height: 12),
      _PinField(controller: _repeat, hint: tr('Ещё раз'), onSubmit: (_) => _createWithPin()),
      _ErrorLine(_error),
      const SizedBox(height: 16),
      FilledButton(onPressed: _createWithPin, child: Text(tr('Создать'))),
      const SizedBox(height: 8),
      TextButton(onPressed: _createWithoutPin, child: Text(tr('Продолжить без PIN'))),
    ],
  );

  Widget _unlock() => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      _header(tr('Опал')),
      _PinField(controller: _pin, hint: 'PIN', autofocus: true, onSubmit: (p) => _open(p, create: false)),
      _ErrorLine(_error),
      const SizedBox(height: 16),
      FilledButton(onPressed: () => _open(_pin.text, create: false), child: Text(tr('Открыть'))),
    ],
  );

  Widget _opening() => Column(
    children: [
      OpalMark(size: 112),
      SizedBox(height: 28),
      StoneDot(luster: Luster.milky, size: 12),
      SizedBox(height: 14),
      Text(tr('Открываем камень…'), style: TextStyle(color: Stone.muted)),
    ],
  );
}

class _Point extends StatelessWidget {
  const _Point({required this.icon, required this.text});
  final IconData icon;
  final String text;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.symmetric(vertical: 8),
    child: Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Icon(icon, size: 20, color: Stone.blue),
        const SizedBox(width: 14),
        Expanded(
          child: Text(text, style: const TextStyle(height: 1.4, color: Stone.text)),
        ),
      ],
    ),
  );
}

class _PinField extends StatelessWidget {
  const _PinField({required this.controller, required this.hint, required this.onSubmit, this.autofocus = false});
  final TextEditingController controller;
  final String hint;
  final ValueChanged<String> onSubmit;
  final bool autofocus;

  @override
  Widget build(BuildContext context) => TextField(
    enableIMEPersonalizedLearning: false,
    controller: controller,
    autofocus: autofocus,
    obscureText: true,
    keyboardType: TextInputType.visiblePassword,
    enableSuggestions: false,
    autocorrect: false,
    textAlign: TextAlign.center,
    style: const TextStyle(fontSize: 20, letterSpacing: 6),
    decoration: InputDecoration(
      hintText: hint,
      hintStyle: const TextStyle(letterSpacing: 1, color: Stone.faint),
    ),
    onSubmitted: onSubmit,
  );
}

class _ErrorLine extends StatelessWidget {
  const _ErrorLine(this.error);
  final String? error;

  @override
  Widget build(BuildContext context) => error == null
      ? const SizedBox(height: 0)
      : Padding(
          padding: const EdgeInsets.only(top: 12),
          child: Text(
            error!,
            textAlign: TextAlign.center,
            style: const TextStyle(color: Stone.danger),
          ),
        );
}
