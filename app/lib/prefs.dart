// prefs.json рядом с базой: простые настройки интерфейса, секретов там нет.
// Каждый пишет только свои ключи и не трогает чужие.

import 'dart:convert';
import 'dart:io';

class Prefs {
  Prefs._();

  static File? _file;

  static void init(String dataDir) => _file = File('$dataDir${Platform.pathSeparator}prefs.json');

  static Map<String, dynamic> read() {
    try {
      return jsonDecode(_file!.readAsStringSync()) as Map<String, dynamic>;
    } catch (_) {
      return {}; // Нет файла или он испорчен — значения по умолчанию.
    }
  }

  static void write(Map<String, dynamic> values) {
    final f = _file;
    if (f == null) return;
    try {
      f.parent.createSync(recursive: true);
      f.writeAsStringSync(jsonEncode({...read(), ...values}));
    } catch (_) {}
  }
}
