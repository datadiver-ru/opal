// О контакте: код безопасности, переименование, удаление.

import 'package:material_ui/material_ui.dart';

import '../backdrop.dart';
import '../model.dart';
import '../theme.dart';
import 'chats.dart';
import '../i18n.dart';

class ContactScreen extends StatelessWidget {
  const ContactScreen({super.key, required this.contactId});
  final String contactId;

  Future<void> _rename(BuildContext context, Contact c) async {
    final ctl = TextEditingController(text: c.name);
    final name = await showDialog<String>(
      context: context,
      builder: (d) => AlertDialog(
        title: Text(tr('Переименовать')),
        content: TextField(
          enableIMEPersonalizedLearning: false,
          controller: ctl,
          autofocus: true,
          decoration: InputDecoration(hintText: tr('Имя видно только вам')),
          onSubmitted: (v) => Navigator.pop(d, v),
        ),
        actions: [
          TextButton(onPressed: () => Navigator.pop(d), child: Text(tr('Отмена'))),
          TextButton(onPressed: () => Navigator.pop(d, ctl.text), child: Text(tr('Сохранить'))),
        ],
      ),
    );
    ctl.dispose();
    if (name == null || name.trim().isEmpty || !context.mounted) return;
    final model = OpalScope.read(context);
    await model.engine.call('rename', {'contact': c.id, 'name': name.trim()});
    await model.refresh();
  }

  Future<void> _delete(BuildContext context, Contact c) async {
    final ok = await showDialog<bool>(
      context: context,
      builder: (d) => AlertDialog(
        title: Text(tr('Удалить «{name}»?', {'name': c.name})),
        content: Text(
          tr('Контакт и вся переписка с ним исчезнут с этого устройства без возможности восстановления. '
          'У собеседника его копия переписки останется.'),
        ),
        actions: [
          TextButton(onPressed: () => Navigator.pop(d, false), child: Text(tr('Отмена'))),
          TextButton(
            onPressed: () => Navigator.pop(d, true),
            child: Text(tr('Удалить'), style: TextStyle(color: Stone.danger)),
          ),
        ],
      ),
    );
    if (ok != true || !context.mounted) return;
    final model = OpalScope.read(context);
    await model.engine.call('delete', {'contact': c.id});
    model.last.remove(c.id);
    await model.refresh();
    if (context.mounted) Navigator.of(context).popUntil((r) => r.isFirst);
  }

  @override
  Widget build(BuildContext context) {
    final c = OpalScope.of(context).contact(contactId);
    if (c == null) return const Scaffold();
    // Движок отдаёт 12 групп по 5 цифр через пробел; показываем сеткой 4 × 3.
    final groups = c.safetyCode.split(' ');
    final rows = [for (var i = 0; i < groups.length; i += 4) groups.sublist(i, (i + 4).clamp(0, groups.length))];
    return Backdrop(
      child: Scaffold(
        backgroundColor: Colors.transparent,

        appBar: AppBar(title: Text(tr('О контакте'))),
        body: Center(
          child: SingleChildScrollView(
            padding: const EdgeInsets.all(24),
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 420),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Center(child: Avatar(name: c.name, size: 76)),
                  const SizedBox(height: 14),
                  Text(
                    c.name,
                    textAlign: TextAlign.center,
                    style: const TextStyle(fontSize: 22, fontWeight: FontWeight.w600),
                  ),
                  const SizedBox(height: 4),
                  Text(
                    tr('в контактах {since}', {'since': sinceDay(c.addedAt)}),
                    textAlign: TextAlign.center,
                    style: const TextStyle(color: Stone.faint, fontSize: 13),
                  ),
                  if (c.devices > 1) ...[
                    const SizedBox(height: 4),
                    Text(
                      tr('у собеседника устройств: {n}', {'n': c.devices}),
                      textAlign: TextAlign.center,
                      style: const TextStyle(color: Stone.faint, fontSize: 13),
                    ),
                  ],
                  const SizedBox(height: 28),
                  Text(
                    tr('КОД БЕЗОПАСНОСТИ'),
                    style: TextStyle(color: Stone.faint, fontSize: 12, letterSpacing: 1.2),
                  ),
                  const SizedBox(height: 10),
                  Container(
                    padding: const EdgeInsets.all(18),
                    decoration: BoxDecoration(
                      color: Stone.graphite2,
                      borderRadius: BorderRadius.circular(16),
                      border: Border.all(color: Stone.line),
                    ),
                    child: Column(
                      children: [
                        for (final row in rows)
                          Padding(
                            padding: const EdgeInsets.symmetric(vertical: 6),
                            child: Row(
                              mainAxisAlignment: MainAxisAlignment.spaceEvenly,
                              children: [
                                for (final g in row)
                                  Text(
                                    g,
                                    style: TextStyle(
                                      fontFamily: Stone.mono,
                                      fontSize: 19,
                                      letterSpacing: 1.5,
                                      color: Stone.milk,
                                    ),
                                  ),
                              ],
                            ),
                          ),
                      ],
                    ),
                  ),
                  const SizedBox(height: 12),
                  Text(
                    tr('Сверьте эти цифры с собеседником при встрече или голосом. Если у обоих одинаковые — '
                    'между вами никого нет и переписку читаете только вы двое.'),
                    style: TextStyle(color: Stone.muted, height: 1.45, fontSize: 13.5),
                  ),
                  const SizedBox(height: 18),
                  SwitchListTile(
                    contentPadding: EdgeInsets.zero,
                    secondary: Icon(c.muted ? Icons.notifications_off_outlined : Icons.notifications_none_rounded),
                    title: Text(tr('Без звука')),
                    subtitle: Text(
                      tr('Сообщения приходят молча, без уведомлений; счётчик непрочитанных остаётся'),
                      style: const TextStyle(fontSize: 12.5, color: Stone.muted),
                    ),
                    value: c.muted,
                    onChanged: (on) async {
                      try {
                        await OpalScope.read(context).setMuted(c.id, on);
                      } catch (e) {
                        if (context.mounted) {
                          ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(humanError(e))));
                        }
                      }
                    },
                  ),
                  const SizedBox(height: 14),
                  OutlinedButton.icon(
                    icon: const Icon(Icons.edit_outlined, size: 18),
                    label: Text(tr('Переименовать')),
                    onPressed: () => _rename(context, c),
                  ),
                  const SizedBox(height: 10),
                  OutlinedButton.icon(
                    style: OutlinedButton.styleFrom(
                      foregroundColor: Stone.danger,
                      side: BorderSide(color: Stone.danger.withValues(alpha: .4)),
                    ),
                    icon: const Icon(Icons.delete_outline, size: 18),
                    label: Text(tr('Удалить контакт и переписку')),
                    onPressed: () => _delete(context, c),
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}
