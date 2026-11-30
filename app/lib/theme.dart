// Графит семейства + игра цвета чёрного опала (ARCHITECTURE.md §15).
// Переливающийся градиент — только на «живых» элементах: статус связи, кнопка
// отправки, значок. Остальное спокойное.

import 'dart:io';
import 'dart:math' as math;

import 'package:material_ui/material_ui.dart';
import 'i18n.dart';

abstract final class Stone {
  static const graphite0 = Color(0xFF111316);
  static const graphite1 = Color(0xFF181B1F);
  static const graphite2 = Color(0xFF22262B);
  static const graphite3 = Color(0xFF2E3339);
  static const line = Color(0xFF353A41);
  static const text = Color(0xFFE6EAEE);
  static const muted = Color(0xFF8B939C);
  static const faint = Color(0xFF5C636B);

  static const milk = Color(0xFFE8EEF3);
  static const blue = Color(0xFF58B6EC);
  static const green = Color(0xFF4FD6A5);
  static const violet = Color(0xFF9A7DF2);
  static const fire = Color(0xFFF4A05E);
  static const danger = Color(0xFFE5675F);

  static const play = [green, blue, violet, fire];

  static const gradient = LinearGradient(
    begin: Alignment.topLeft,
    end: Alignment.bottomRight,
    colors: [green, blue, violet, fire],
    stops: [0, .35, .7, 1],
  );

  /// Bahnschrift — шрифт семейства, есть в Windows. На Android пока системный.
  static String? get font => Platform.isWindows ? 'Bahnschrift' : null;
  static String get mono => Platform.isWindows ? 'Consolas' : 'monospace';

  static ThemeData theme() {
    final scheme = ColorScheme.fromSeed(seedColor: blue, brightness: Brightness.dark).copyWith(
      surface: graphite1,
      surfaceContainerLowest: graphite0,
      surfaceContainerLow: graphite1,
      surfaceContainer: graphite2,
      surfaceContainerHigh: graphite2,
      surfaceContainerHighest: graphite3,
      primary: milk,
      onPrimary: graphite0,
      secondary: blue,
      error: danger,
      outline: line,
      outlineVariant: line,
      onSurface: text,
      onSurfaceVariant: muted,
    );
    final base = ThemeData(colorScheme: scheme, fontFamily: font, useMaterial3: true);
    return base.copyWith(
      scaffoldBackgroundColor: graphite0,
      appBarTheme: const AppBarTheme(
        // Над фоном «Жила опала» шапка прозрачная.
        backgroundColor: Colors.transparent,
        surfaceTintColor: Colors.transparent,
        elevation: 0,
        scrolledUnderElevation: 0,
        centerTitle: false,
      ),
      dividerTheme: const DividerThemeData(color: line, space: 1, thickness: 1),
      inputDecorationTheme: InputDecorationTheme(
        filled: true,
        fillColor: graphite2,
        hintStyle: const TextStyle(color: faint),
        contentPadding: const EdgeInsets.symmetric(horizontal: 16, vertical: 14),
        border: OutlineInputBorder(borderRadius: BorderRadius.circular(12), borderSide: BorderSide.none),
        focusedBorder: OutlineInputBorder(
          borderRadius: BorderRadius.circular(12),
          borderSide: const BorderSide(color: blue, width: 1.2),
        ),
      ),
      filledButtonTheme: FilledButtonThemeData(
        style: FilledButton.styleFrom(
          backgroundColor: milk,
          foregroundColor: graphite0,
          minimumSize: const Size(0, 48),
          shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(12)),
          textStyle: TextStyle(fontFamily: font, fontSize: 15, fontWeight: FontWeight.w600),
        ),
      ),
      outlinedButtonTheme: OutlinedButtonThemeData(
        style: OutlinedButton.styleFrom(
          foregroundColor: text,
          minimumSize: const Size(0, 48),
          side: const BorderSide(color: line),
          shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(12)),
          textStyle: TextStyle(fontFamily: font, fontSize: 15),
        ),
      ),
      textButtonTheme: TextButtonThemeData(style: TextButton.styleFrom(foregroundColor: muted)),
      snackBarTheme: const SnackBarThemeData(
        backgroundColor: graphite3,
        contentTextStyle: TextStyle(color: text),
        behavior: SnackBarBehavior.floating,
      ),
      dialogTheme: const DialogThemeData(backgroundColor: graphite2),
      listTileTheme: const ListTileThemeData(iconColor: muted),
    );
  }
}

/// Состояние связи как состояние камня (§15.2).
enum Luster {
  /// Тусклый — связи нет, сообщения ждут.
  dull,

  /// Молочный — подключаемся.
  milky,

  /// Переливается — в сети.
  play,
}

/// Маленький «камень»: тусклый, молочный (мерцает) или переливается.
class StoneDot extends StatefulWidget {
  const StoneDot({super.key, required this.luster, this.size = 10});
  final Luster luster;
  final double size;

  @override
  State<StoneDot> createState() => _StoneDotState();
}

class _StoneDotState extends State<StoneDot> with SingleTickerProviderStateMixin {
  late final AnimationController _t = AnimationController(vsync: this, duration: const Duration(seconds: 6));

  @override
  void initState() {
    super.initState();
    _sync();
  }

  @override
  void didUpdateWidget(StoneDot old) {
    super.didUpdateWidget(old);
    _sync();
  }

  void _sync() {
    if (widget.luster == Luster.dull) {
      _t.stop();
    } else if (!_t.isAnimating) {
      _t.repeat();
    }
  }

  @override
  void dispose() {
    _t.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return AnimatedBuilder(
      animation: _t,
      builder: (context, _) {
        final s = widget.size;
        final v = _t.value;
        final decoration = switch (widget.luster) {
          Luster.dull => const BoxDecoration(shape: BoxShape.circle, color: Stone.faint),
          Luster.milky => BoxDecoration(
            shape: BoxShape.circle,
            color: Color.lerp(Stone.muted, Stone.milk, (math.sin(v * math.pi * 6) + 1) / 2),
          ),
          Luster.play => BoxDecoration(
            shape: BoxShape.circle,
            gradient: SweepGradient(
              colors: const [...Stone.play, Stone.green],
              transform: GradientRotation(v * math.pi * 2),
            ),
            boxShadow: [BoxShadow(color: Stone.blue.withValues(alpha: .35), blurRadius: s * .9)],
          ),
        };
        return Container(width: s, height: s, decoration: decoration);
      },
    );
  }
}

/// Текст, окрашенный игрой цвета.
class OpalText extends StatelessWidget {
  const OpalText(this.text, {super.key, this.style});
  final String text;
  final TextStyle? style;

  @override
  Widget build(BuildContext context) {
    return ShaderMask(
      blendMode: BlendMode.srcIn,
      shaderCallback: (r) => Stone.gradient.createShader(r),
      child: Text(text, style: style),
    );
  }
}

/// Значок приложения.
class OpalMark extends StatelessWidget {
  const OpalMark({super.key, this.size = 96});
  final double size;

  @override
  Widget build(BuildContext context) =>
      Image.asset('assets/opal-256.png', width: size, height: size, filterQuality: FilterQuality.medium);
}

String two(int n) => n.toString().padLeft(2, '0');

/// «14:05» сегодня, «вчера», «12.11» в этом году, «12.11.25» раньше.
String shortTime(int unix) {
  final t = DateTime.fromMillisecondsSinceEpoch(unix * 1000);
  final now = DateTime.now();
  final today = DateTime(now.year, now.month, now.day);
  final day = DateTime(t.year, t.month, t.day);
  if (day == today) return '${two(t.hour)}:${two(t.minute)}';
  if (today.difference(day).inDays == 1) return tr('вчера');
  if (t.year == now.year) return '${two(t.day)}.${two(t.month)}';
  return '${two(t.day)}.${two(t.month)}.${two(t.year % 100)}';
}

/// «с сегодняшнего дня», «со вчерашнего дня», «с 12.11».
String sinceDay(int unix) {
  final s = shortTime(unix);
  if (s.contains(':')) return tr('с сегодняшнего дня');
  if (s == tr('вчера')) return tr('со вчерашнего дня');
  return tr('с {s}', {'s': s});
}

/// «сегодня», «вчера», «12.11».
String onDay(int unix) {
  final s = shortTime(unix);
  return s.contains(':') ? tr('сегодня') : s;
}

String clock(int unix) {
  final t = DateTime.fromMillisecondsSinceEpoch(unix * 1000);
  return '${two(t.hour)}:${two(t.minute)}';
}
