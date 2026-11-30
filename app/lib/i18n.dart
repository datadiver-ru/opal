// Языки интерфейса: русский и английский.
//
// Ключ перевода — сам русский текст: в коде остаётся `tr('Пригласить')`, и его
// легко читать. Английский — в словаре en.dart. Подстановки — {имя}:
// `tr('Получено мостов: {n}', {'n': 3})`.
//
// tools/check-i18n.py проверяет, что у каждой строки есть перевод и что
// подстановки в переводе те же. Android-часть выбирает язык так же (Lang.kt).

import 'dart:ui' show PlatformDispatcher;

import 'package:flutter/widgets.dart';

import 'en.dart';
import 'prefs.dart';
import 'win_title.dart';

enum Lang { ru, en }

class I18n {
  I18n._();

  /// Языки, носители которых обычно читают по-русски: им — русский по умолчанию.
  static const _russianReaders = {'ru', 'be', 'uk', 'kk', 'ky', 'uz', 'tg', 'tk'};

  /// Выбор в настройках: null — как в системе.
  static Lang? chosen;

  /// Язык по системе.
  static Lang get system {
    final code = PlatformDispatcher.instance.locale.languageCode.toLowerCase();
    return _russianReaders.contains(code) ? Lang.ru : Lang.en;
  }

  /// Язык сейчас.
  static Lang get lang => chosen ?? system;

  /// Прочитать выбор из prefs.json (после того как Prefs знает папку).
  static void load() {
    chosen = switch (Prefs.read()['lang']) {
      'ru' => Lang.ru,
      'en' => Lang.en,
      _ => null,
    };
    if (chosen != null) setWindowTitle(tr('Опал'));
  }

  /// Сохранить выбор (null — как в системе) и перерисовать все экраны на месте.
  static void choose(Lang? lang) {
    chosen = lang;
    Prefs.write({'lang': lang?.name ?? 'system'});
    setWindowTitle(tr('Опал'));
    void mark(Element e) {
      e.markNeedsBuild();
      e.visitChildren(mark);
    }

    WidgetsBinding.instance.rootElement?.visitChildren(mark);
  }
}

/// Перевод строки `ru` на текущий язык, с подстановкой `{имя}` из `args`.
String tr(String ru, [Map<String, Object?> args = const {}]) {
  var s = I18n.lang == Lang.en ? (en[ru] ?? ru) : ru;
  args.forEach((k, v) => s = s.replaceAll('{$k}', '$v'));
  return s;
}

/// Слово в нужной форме для числа: plural(5, 'минута', 'минуты', 'минут', 'minute', 'minutes').
String plural(int n, String one, String few, String many, String enOne, String enMany) {
  if (I18n.lang == Lang.en) return n == 1 ? enOne : enMany;
  final m10 = n % 10, m100 = n % 100;
  if (m10 == 1 && m100 != 11) return one;
  if (m10 >= 2 && m10 <= 4 && (m100 < 12 || m100 > 14)) return few;
  return many;
}
