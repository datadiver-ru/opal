import 'package:material_ui/material_ui.dart';

import 'autolock.dart';
import 'backdrop.dart';
import 'background.dart';
import 'model.dart';
import 'platform.dart';
import 'screens/chats.dart';
import 'screens/gate.dart';
import 'sound.dart';
import 'theme.dart';
import 'i18n.dart';

void main() {
  WidgetsFlutterBinding.ensureInitialized();
  runApp(const OpalApp());
}

class OpalApp extends StatefulWidget {
  const OpalApp({super.key});

  @override
  State<OpalApp> createState() => _OpalAppState();
}

class _OpalAppState extends State<OpalApp> {
  OpalModel? _model;
  final _keys = FocusNode(skipTraversal: true, canRequestFocus: false);
  Object? _fatal;

  @override
  void initState() {
    super.initState();
    _boot();
  }

  Future<void> _boot() async {
    try {
      final device = await Device.detect();
      await Sounds.init(device.dataDir);
      I18n.load();
      Background.instance.init();
      final model = OpalModel(device);
      await model.probe();
      // Без PIN открываем сразу, не дожидаясь окна: на Android Опал может
      // запуститься в фоне (после перезагрузки), когда окна ещё нет.
      if (model.storeKind == 1) {
        try {
          await model.unlock();
        } catch (_) {
          // Ворота покажут ошибку и попробуют снова.
        }
      }
      AutoLock.instance.attach(model);
      setState(() => _model = model);
    } catch (e) {
      setState(() => _fatal = e);
    }
  }

  @override
  Widget build(BuildContext context) {
    final model = _model;
    return MaterialApp(
      title: tr('Опал'),
      navigatorKey: AutoLock.instance.navigator,
      debugShowCheckedModeBanner: false,
      theme: Stone.theme(),
      // Модель — над навигатором, чтобы её видели и открытые поверх экраны.
      builder: (context, child) => Listener(
        // Любое касание или клик — Опал в руках, автоблокировка ждёт заново.
        onPointerDown: (_) => AutoLock.instance.activity(),
        child: KeyboardListener(
          focusNode: _keys,
          onKeyEvent: (_) => AutoLock.instance.activity(),
          child: OpalSplash(
            child: model == null ? child! : OpalScope(model: model, child: child!),
          ),
        ),
      ),
      home: switch ((model, _fatal)) {
        (_, final Object e) => Scaffold(
          body: Center(child: Text(tr('Опал не запустился:\n{e}', {'e': e}), textAlign: TextAlign.center)),
        ),
        (null, _) => const Scaffold(body: SizedBox()),
        (OpalModel(), _) => const _Root(),
      },
    );
  }
}

/// Пока хранилище закрыто — ворота (приветствие, PIN), потом — чаты.
class _Root extends StatelessWidget {
  const _Root();

  @override
  Widget build(BuildContext context) {
    final model = OpalScope.of(context);
    return AnimatedSwitcher(
      duration: const Duration(milliseconds: 280),
      child: model.unlocked ? const ChatsScreen(key: ValueKey('chats')) : Gate(key: ValueKey('gate${model.storeKind}')),
    );
  }
}
