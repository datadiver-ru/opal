// Фон «Жила опала», заставка (только Windows) и пасхалка с Кирой.
//
// Фон — под каждым экраном, но с разной силой: на воротах (приветствие, PIN) камень
// виден, в переписке он едва угадывается, чтобы не мешать читать.

import 'dart:io';
import 'dart:math' as math;

import 'package:flutter/foundation.dart';
import 'package:material_ui/material_ui.dart';

import 'theme.dart';
import 'i18n.dart';

enum Depth {
  /// Ворота: камень хорошо виден.
  open,

  /// Списки, настройки: притушён.
  calm,

  /// Переписка: едва угадывается.
  deep,
}

class Backdrop extends StatelessWidget {
  const Backdrop({super.key, required this.child, this.depth = Depth.calm});
  final Widget child;
  final Depth depth;

  @override
  Widget build(BuildContext context) {
    final size = MediaQuery.sizeOf(context);
    final asset = size.width >= size.height ? 'assets/vein-wide.webp' : 'assets/vein-tall.webp';
    // Сверху темнее (там текст), к низу камень проступает.
    final (top, bottom) = switch (depth) {
      Depth.open => (.55, .10),
      Depth.calm => (.86, .62),
      Depth.deep => (.93, .82),
    };
    return Stack(
      fit: StackFit.expand,
      children: [
        const ColoredBox(color: Stone.graphite0),
        Image.asset(
          asset,
          fit: BoxFit.cover,
          alignment: Alignment.bottomCenter,
          filterQuality: FilterQuality.medium,
          // Нет картинки в сборке — просто графит.
          errorBuilder: (_, _, _) => const SizedBox(),
        ),
        DecoratedBox(
          decoration: BoxDecoration(
            gradient: LinearGradient(
              begin: Alignment.topCenter,
              end: Alignment.bottomCenter,
              colors: [
                Stone.graphite0.withValues(alpha: top),
                Stone.graphite0.withValues(alpha: bottom),
              ],
            ),
          ),
        ),
        child,
      ],
    );
  }
}

/// Заставка при запуске на Windows: камень проступает из темноты, по нему пробегает
/// игра цвета, и всё растворяется. Щелчок — пропустить. Никаких персонажей: Кира —
/// пасхалка (см. [showKira]).
class OpalSplash extends StatefulWidget {
  const OpalSplash({super.key, required this.child});
  final Widget child;

  /// Только на компьютере: на телефоне заставка лишь выдавала бы приложение (§14.2).
  static bool get enabled => Platform.isWindows;

  @override
  State<OpalSplash> createState() => _OpalSplashState();
}

class _OpalSplashState extends State<OpalSplash> with SingleTickerProviderStateMixin {
  // В отладке OPAL_SPLASH_SLOW=1 растягивает заставку — чтобы рассмотреть.
  late final AnimationController _t = AnimationController(
    vsync: this,
    duration: Duration(milliseconds: kDebugMode && Platform.environment['OPAL_SPLASH_SLOW'] == '1' ? 12000 : 2200),
  )
    ..addStatusListener((s) {
      if (s == AnimationStatus.completed && mounted) setState(() => _done = true);
    })
    ..forward();
  bool _done = !OpalSplash.enabled;

  @override
  void dispose() {
    _t.dispose();
    super.dispose();
  }

  void _skip() {
    if (_t.value < .8) _t.animateTo(1, duration: const Duration(milliseconds: 350), curve: Curves.easeOut);
  }

  @override
  Widget build(BuildContext context) {
    if (_done) return widget.child;
    return Stack(
      fit: StackFit.expand,
      children: [
        widget.child,
        GestureDetector(
          onTap: _skip,
          child: AnimatedBuilder(
            animation: _t,
            builder: (context, _) {
              final v = _t.value;
              // 0–0.3 камень проступает, 0.25–0.7 игра цвета, 0.75–1 растворение.
              final appear = Curves.easeOut.transform((v / .3).clamp(0, 1));
              final vanish = Curves.easeIn.transform(((v - .75) / .25).clamp(0, 1));
              return Opacity(
                opacity: 1 - vanish,
                // Material — чтобы у текста был стиль темы (над навигатором его нет).
                child: Material(
                  color: Stone.graphite0,
                  child: Stack(
                    fit: StackFit.expand,
                    children: [
                      Center(
                        child: Opacity(
                          opacity: appear,
                          child: Transform.scale(
                            scale: .92 + .08 * Curves.easeOut.transform((v / .6).clamp(0, 1)),
                            child: Column(
                              mainAxisSize: MainAxisSize.min,
                              children: [
                                const OpalMark(size: 128),
                                const SizedBox(height: 22),
                                Opacity(
                                  opacity: Curves.easeOut.transform(((v - .2) / .3).clamp(0, 1)),
                                  child: OpalText(
                                    tr('ОПАЛ'),
                                    style: TextStyle(fontSize: 26, letterSpacing: 12, fontWeight: FontWeight.w600),
                                  ),
                                ),
                              ],
                            ),
                          ),
                        ),
                      ),
                      _Sweep(((v - .25) / .45).clamp(0.0, 1.0), strength: .18),
                    ],
                  ),
                ),
              );
            },
          ),
        ),
      ],
    );
  }
}

/// Полоса игры цвета: один раз проходит по экрану по диагонали (t от 0 до 1).
class _Sweep extends StatelessWidget {
  const _Sweep(this.t, {required this.strength});
  final double t;
  final double strength;

  @override
  Widget build(BuildContext context) {
    if (t <= 0 || t >= 1) return const SizedBox();
    return IgnorePointer(
      child: Opacity(
        opacity: math.sin(t * math.pi) * strength,
        child: DecoratedBox(
          decoration: BoxDecoration(
            gradient: LinearGradient(
              begin: Alignment.topLeft,
              end: Alignment.bottomRight,
              colors: const [Colors.transparent, Stone.green, Stone.blue, Stone.violet, Colors.transparent],
              stops: [
                (t - .25).clamp(0, 1),
                (t - .1).clamp(0, 1),
                t,
                (t + .1).clamp(0, 1),
                (t + .25).clamp(0, 1),
              ],
            ),
            backgroundBlendMode: BlendMode.screen,
          ),
        ),
      ),
    );
  }
}

/// Пасхалка: Кира-страж на мгновение выходит из тени. Вызывается только вручную
/// (семь касаний по камню в «О приложении»), поэтому ничего не выдаёт и на телефоне.
Future<void> showKira(BuildContext context) => showGeneralDialog(
  context: context,
  barrierDismissible: true,
  barrierLabel: tr('Кира'),
  barrierColor: Colors.transparent,
  transitionDuration: Duration.zero,
  pageBuilder: (_, _, _) => const _Kira(),
);

class _Kira extends StatefulWidget {
  const _Kira();

  @override
  State<_Kira> createState() => _KiraState();
}

class _KiraState extends State<_Kira> with SingleTickerProviderStateMixin {
  late final AnimationController _t = AnimationController(vsync: this, duration: const Duration(milliseconds: 6500))
    ..addStatusListener((s) {
      if (s == AnimationStatus.completed && mounted) Navigator.of(context).pop();
    })
    ..forward();

  @override
  void dispose() {
    _t.dispose();
    super.dispose();
  }

  void _leave() {
    if (_t.value < .85) _t.animateTo(1, duration: const Duration(milliseconds: 500), curve: Curves.easeOut);
  }

  @override
  Widget build(BuildContext context) {
    return GestureDetector(
      onTap: _leave,
      child: AnimatedBuilder(
        animation: _t,
        builder: (context, _) {
          final v = _t.value;
          // 0–0.2 выходит из тени, 0.25–0.6 игра цвета по плащу, 0.85–1 уходит.
          final appear = Curves.easeOut.transform((v / .2).clamp(0, 1));
          final vanish = Curves.easeIn.transform(((v - .85) / .15).clamp(0, 1));
          return Opacity(
            opacity: 1 - vanish,
            child: Material(
              color: Stone.graphite0,
              child: Stack(
                fit: StackFit.expand,
                children: [
                  Opacity(
                    opacity: appear,
                    child: Transform.scale(
                      scale: 1.05 - .05 * Curves.easeOut.transform(v) + .03 * vanish,
                      child: Image.asset(
                        'assets/kira-shadow.webp',
                        fit: BoxFit.cover,
                        errorBuilder: (_, _, _) => const SizedBox(),
                      ),
                    ),
                  ),
                  _Sweep(((v - .25) / .35).clamp(0.0, 1.0), strength: .2),
                  Positioned(
                    left: 24,
                    right: 24,
                    bottom: 40,
                    child: Opacity(
                      opacity: Curves.easeOut.transform(((v - .3) / .2).clamp(0, 1)),
                      child: Text(
                        tr('Кира на страже. Её никто не видит — и тебя тоже.'),
                        textAlign: TextAlign.center,
                        style: TextStyle(
                          color: Stone.milk,
                          fontSize: 15,
                          letterSpacing: .6,
                          shadows: [Shadow(color: Colors.black, blurRadius: 12)],
                        ),
                      ),
                    ),
                  ),
                ],
              ),
            ),
          );
        },
      ),
    );
  }
}
