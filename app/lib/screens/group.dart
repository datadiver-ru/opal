// Группы: создание, приглашение в группу, состав и управление.

import 'package:material_ui/material_ui.dart';

import '../backdrop.dart';
import '../i18n.dart';
import '../model.dart';
import '../theme.dart';
import 'chats.dart';

void _snack(BuildContext context, Object e) =>
    ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(humanError(e))));

/// Новая группа: название, моё имя в ней и кого позвать. Возвращает id группы.
Future<String?> createGroupDialog(BuildContext context) =>
    Navigator.of(context).push<String>(MaterialPageRoute(builder: (_) => const _CreateGroupScreen()));

class _CreateGroupScreen extends StatefulWidget {
  const _CreateGroupScreen();

  @override
  State<_CreateGroupScreen> createState() => _CreateGroupScreenState();
}

class _CreateGroupScreenState extends State<_CreateGroupScreen> {
  final _name = TextEditingController();
  final _nick = TextEditingController();
  final Set<String> _picked = {};
  bool _busy = false;

  @override
  void dispose() {
    _name.dispose();
    _nick.dispose();
    super.dispose();
  }

  bool get _ready => _name.text.trim().isNotEmpty && _nick.text.trim().isNotEmpty && !_busy;

  Future<void> _create() async {
    final model = OpalScope.read(context);
    setState(() => _busy = true);
    try {
      final id = await model.createGroup(_name.text.trim(), _nick.text.trim());
      for (final c in _picked) {
        await model.inviteToGroup(id, c);
      }
      if (mounted) Navigator.of(context).pop(id);
    } catch (e) {
      if (!mounted) return;
      if (context.mounted) _snack(context, e);
      setState(() => _busy = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final model = OpalScope.of(context);
    return Backdrop(
      child: Scaffold(
        backgroundColor: Colors.transparent,
        appBar: AppBar(title: Text(tr('Новая группа'))),
        body: Center(
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 460),
            child: ListView(
              padding: const EdgeInsets.all(24),
              children: [
                TextField(
                  enableIMEPersonalizedLearning: false,
                  controller: _name,
                  autofocus: true,
                  maxLength: 100,
                  decoration: InputDecoration(labelText: tr('Название группы')),
                  onChanged: (_) => setState(() {}),
                ),
                TextField(
                  enableIMEPersonalizedLearning: false,
                  controller: _nick,
                  maxLength: 64,
                  decoration: InputDecoration(
                    labelText: tr('Ваше имя в группе'),
                    helperText: tr('Так вас увидят участники, которых вы не знаете'),
                  ),
                  onChanged: (_) => setState(() {}),
                ),
                const SizedBox(height: 20),
                Text(tr('КОГО ПОЗВАТЬ'), style: const TextStyle(color: Stone.faint, fontSize: 12, letterSpacing: 1.2)),
                const SizedBox(height: 6),
                for (final c in model.contacts)
                  CheckboxListTile(
                    contentPadding: EdgeInsets.zero,
                    secondary: Avatar(name: c.name, size: 36),
                    title: Text(c.name, maxLines: 1, overflow: TextOverflow.ellipsis),
                    value: _picked.contains(c.id),
                    onChanged: (on) => setState(() => on == true ? _picked.add(c.id) : _picked.remove(c.id)),
                  ),
                const SizedBox(height: 8),
                Text(
                  tr('Каждый получит приглашение и сам решит, вступать ли. Вы — создатель: только вы зовёте '
                      'и убираете участников. До 50 человек.'),
                  style: const TextStyle(color: Stone.muted, fontSize: 13, height: 1.4),
                ),
                const SizedBox(height: 20),
                FilledButton(
                  onPressed: _ready ? _create : null,
                  child: _busy
                      ? const SizedBox(width: 18, height: 18, child: CircularProgressIndicator(strokeWidth: 2))
                      : Text(tr('Создать')),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

/// Спросить имя, под которым я буду в группе.
Future<String?> _askNick(BuildContext context, String group) async {
  final ctl = TextEditingController();
  final nick = await showDialog<String>(
    context: context,
    builder: (d) => AlertDialog(
      title: Text(tr('Вступить в «{name}»', {'name': group})),
      content: TextField(
        enableIMEPersonalizedLearning: false,
        controller: ctl,
        autofocus: true,
        maxLength: 64,
        decoration: InputDecoration(
          labelText: tr('Ваше имя в группе'),
          helperText: tr('Так вас увидят участники, которых вы не знаете'),
        ),
        onSubmitted: (v) => Navigator.pop(d, v),
      ),
      actions: [
        TextButton(onPressed: () => Navigator.pop(d), child: Text(tr('Отмена'))),
        TextButton(onPressed: () => Navigator.pop(d, ctl.text), child: Text(tr('Вступить'))),
      ],
    ),
  );
  ctl.dispose();
  final t = nick?.trim();
  return t == null || t.isEmpty ? null : t;
}

/// Приглашение в группу в списке чатов: вступить или отказаться.
class GroupInviteTile extends StatelessWidget {
  const GroupInviteTile({super.key, required this.invite, required this.onJoined});
  final GroupInvite invite;
  final ValueChanged<String> onJoined;

  Future<void> _join(BuildContext context) async {
    final nick = await _askNick(context, invite.name);
    if (nick == null || !context.mounted) return;
    try {
      await OpalScope.read(context).acceptGroupInvite(invite.group, nick);
      onJoined(invite.group);
    } catch (e) {
      if (context.mounted) _snack(context, e);
    }
  }

  Future<void> _decline(BuildContext context) async {
    try {
      await OpalScope.read(context).declineGroupInvite(invite.group);
    } catch (e) {
      if (context.mounted) _snack(context, e);
    }
  }

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.fromLTRB(12, 4, 12, 8),
    child: Container(
      padding: const EdgeInsets.fromLTRB(14, 12, 8, 6),
      decoration: BoxDecoration(
        color: Stone.graphite2,
        borderRadius: BorderRadius.circular(12),
        border: Border.all(color: Stone.blue.withValues(alpha: .25)),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              Avatar(name: invite.name, size: 36, group: true),
              const SizedBox(width: 12),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(invite.name, maxLines: 1, overflow: TextOverflow.ellipsis, style: const TextStyle(fontWeight: FontWeight.w600)),
                    Text(
                      tr('{name} зовёт вас в группу', {'name': invite.fromName}),
                      style: const TextStyle(color: Stone.muted, fontSize: 13),
                    ),
                  ],
                ),
              ),
            ],
          ),
          Row(
            mainAxisAlignment: MainAxisAlignment.end,
            children: [
              TextButton(onPressed: () => _decline(context), child: Text(tr('Отказаться'))),
              TextButton(onPressed: () => _join(context), child: Text(tr('Вступить'))),
            ],
          ),
        ],
      ),
    ),
  );
}

/// О группе: состав, кто кем представлен, управление.
class GroupScreen extends StatelessWidget {
  const GroupScreen({super.key, required this.groupId});
  final String groupId;

  Future<void> _rename(BuildContext context, Group g) async {
    final ctl = TextEditingController(text: g.name);
    final name = await showDialog<String>(
      context: context,
      builder: (d) => AlertDialog(
        title: Text(tr('Название группы')),
        content: TextField(
          enableIMEPersonalizedLearning: false,
          controller: ctl,
          autofocus: true,
          maxLength: 100,
          decoration: InputDecoration(hintText: tr('Новое название увидят все участники')),
          onSubmitted: (v) => Navigator.pop(d, v),
        ),
        actions: [
          TextButton(onPressed: () => Navigator.pop(d), child: Text(tr('Отмена'))),
          TextButton(onPressed: () => Navigator.pop(d, ctl.text), child: Text(tr('Сохранить'))),
        ],
      ),
    );
    ctl.dispose();
    if (name == null || name.trim().isEmpty || name.trim() == g.name || !context.mounted) return;
    try {
      await OpalScope.read(context).renameGroup(g.id, name.trim());
    } catch (e) {
      if (context.mounted) _snack(context, e);
    }
  }

  Future<void> _add(BuildContext context, Group g) async {
    final model = OpalScope.read(context);
    final inside = {for (final m in g.members) ?m.contact, ...g.invited};
    final free = model.contacts.where((c) => !inside.contains(c.id)).toList();
    if (free.isEmpty) {
      ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(tr('Все ваши контакты уже в группе'))));
      return;
    }
    final to = await showModalBottomSheet<String>(
      context: context,
      backgroundColor: Stone.graphite2,
      showDragHandle: true,
      isScrollControlled: true,
      builder: (context) => SafeArea(
        child: ConstrainedBox(
          constraints: BoxConstraints(maxHeight: MediaQuery.of(context).size.height * .7),
          child: ListView(
            shrinkWrap: true,
            children: [
              for (final c in free)
                ListTile(
                  leading: Avatar(name: c.name, size: 36),
                  title: Text(c.name, maxLines: 1, overflow: TextOverflow.ellipsis),
                  onTap: () => Navigator.of(context).pop(c.id),
                ),
            ],
          ),
        ),
      ),
    );
    if (to == null || !context.mounted) return;
    try {
      await model.inviteToGroup(g.id, to);
    } catch (e) {
      if (context.mounted) _snack(context, e);
    }
  }

  Future<void> _remove(BuildContext context, Group g, GroupMember m) async {
    final ok = await _confirm(
      context,
      tr('Убрать «{name}» из группы?', {'name': m.nick}),
      tr('Участник больше не увидит новых сообщений. Ключ группы сменится у всех автоматически.'),
      tr('Убрать'),
    );
    if (!ok || !context.mounted) return;
    try {
      await OpalScope.read(context).removeFromGroup(g.id, m.identity);
    } catch (e) {
      if (context.mounted) _snack(context, e);
    }
  }

  Future<void> _leave(BuildContext context, Group g) async {
    final ok = await _confirm(
      context,
      g.admin ? tr('Распустить группу?') : tr('Выйти из группы?'),
      g.admin
          ? tr('Вы создатель: если выйти, группа закроется у всех участников. Переписка у каждого останется.')
          : tr('Новые сообщения перестанут приходить. Вернуться можно, только если создатель позовёт снова.'),
      g.admin ? tr('Распустить') : tr('Выйти'),
    );
    if (!ok || !context.mounted) return;
    try {
      await OpalScope.read(context).leaveGroup(g.id);
    } catch (e) {
      if (context.mounted) _snack(context, e);
    }
  }

  Future<void> _delete(BuildContext context, Group g) async {
    final ok = await _confirm(
      context,
      tr('Удалить «{name}»?', {'name': g.name}),
      g.active
          ? (g.admin
                ? tr('Группа закроется у всех, а переписка исчезнет с этого устройства без возможности восстановления.')
                : tr('Вы выйдете из группы, а переписка исчезнет с этого устройства без возможности восстановления.'))
          : tr('Переписка исчезнет с этого устройства без возможности восстановления.'),
      tr('Удалить'),
    );
    if (!ok || !context.mounted) return;
    try {
      await OpalScope.read(context).deleteGroup(g.id);
      if (context.mounted) Navigator.of(context).popUntil((r) => r.isFirst);
    } catch (e) {
      if (context.mounted) _snack(context, e);
    }
  }

  static Future<bool> _confirm(BuildContext context, String title, String text, String action) async =>
      await showDialog<bool>(
        context: context,
        builder: (d) => AlertDialog(
          title: Text(title),
          content: Text(text),
          actions: [
            TextButton(onPressed: () => Navigator.pop(d, false), child: Text(tr('Отмена'))),
            TextButton(
              onPressed: () => Navigator.pop(d, true),
              child: Text(action, style: const TextStyle(color: Stone.danger)),
            ),
          ],
        ),
      ) ==
      true;

  String _status(Group g) {
    if (g.joining) return tr('ждём, пока создатель добавит вас');
    if (g.left) return tr('вы больше не в группе');
    return tr('участников: {n}', {'n': g.members.length});
  }

  @override
  Widget build(BuildContext context) {
    final model = OpalScope.of(context);
    final g = model.group(groupId);
    if (g == null) return const Scaffold();
    final strangers = g.members.any((m) => !m.me && m.contact == null);
    return Backdrop(
      child: Scaffold(
        backgroundColor: Colors.transparent,
        appBar: AppBar(title: Text(tr('О группе'))),
        body: Center(
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 460),
            child: ListView(
              padding: const EdgeInsets.all(24),
              children: [
                Center(child: Avatar(name: g.name, size: 76, group: true)),
                const SizedBox(height: 14),
                Text(g.name, textAlign: TextAlign.center, style: const TextStyle(fontSize: 22, fontWeight: FontWeight.w600)),
                const SizedBox(height: 4),
                Text(_status(g), textAlign: TextAlign.center, style: const TextStyle(color: Stone.faint, fontSize: 13)),
                const SizedBox(height: 24),
                Text(tr('УЧАСТНИКИ'), style: const TextStyle(color: Stone.faint, fontSize: 12, letterSpacing: 1.2)),
                const SizedBox(height: 6),
                for (final m in g.members)
                  ListTile(
                    contentPadding: EdgeInsets.zero,
                    leading: Avatar(name: m.nick, size: 36),
                    title: Text(m.me ? tr('{name} (вы)', {'name': m.nick}) : m.nick, maxLines: 1, overflow: TextOverflow.ellipsis),
                    subtitle: Text(
                      [
                        if (m.admin) tr('создатель'),
                        if (!m.me && m.contact != null) tr('в контактах: {name}', {'name': model.contact(m.contact!)?.name ?? ''}),
                        if (!m.me && m.contact == null) tr('представлен создателем'),
                      ].join(' · '),
                      style: const TextStyle(fontSize: 12.5, color: Stone.muted),
                    ),
                    trailing: g.admin && !m.me && g.active
                        ? IconButton(
                            tooltip: tr('Убрать из группы'),
                            icon: const Icon(Icons.person_remove_outlined),
                            onPressed: () => _remove(context, g, m),
                          )
                        : null,
                  ),
                for (final c in g.invited)
                  ListTile(
                    contentPadding: EdgeInsets.zero,
                    leading: const Icon(Icons.hourglass_top_rounded),
                    title: Text(model.contact(c)?.name ?? tr('контакт')),
                    subtitle: Text(tr('позван, ждём ответа'), style: const TextStyle(fontSize: 12.5, color: Stone.faint)),
                  ),
                if (strangers) ...[
                  const SizedBox(height: 8),
                  Text(
                    tr('Участников, которых нет у вас в контактах, представил создатель группы. Их ключи вы '
                        'знаете с его слов — если не доверяете ему, не пишите в группе лишнего.'),
                    style: const TextStyle(color: Stone.muted, fontSize: 13, height: 1.4),
                  ),
                ],
                const SizedBox(height: 16),
                if (g.active)
                  SwitchListTile(
                    contentPadding: EdgeInsets.zero,
                    secondary: Icon(g.muted ? Icons.notifications_off_outlined : Icons.notifications_none_rounded),
                    title: Text(tr('Без звука')),
                    value: g.muted,
                    onChanged: (on) async {
                      try {
                        await model.setMuted(g.id, on);
                      } catch (e) {
                        if (context.mounted) _snack(context, e);
                      }
                    },
                  ),
                if (g.admin && g.active) ...[
                  const SizedBox(height: 10),
                  OutlinedButton.icon(
                    icon: const Icon(Icons.person_add_alt_outlined, size: 18),
                    label: Text(tr('Позвать участника')),
                    onPressed: () => _add(context, g),
                  ),
                  const SizedBox(height: 10),
                  OutlinedButton.icon(
                    icon: const Icon(Icons.edit_outlined, size: 18),
                    label: Text(tr('Переименовать')),
                    onPressed: () => _rename(context, g),
                  ),
                ],
                if (g.active) ...[
                  const SizedBox(height: 10),
                  OutlinedButton.icon(
                    icon: const Icon(Icons.logout_rounded, size: 18),
                    label: Text(g.admin ? tr('Распустить группу') : tr('Выйти из группы')),
                    onPressed: () => _leave(context, g),
                  ),
                ],
                const SizedBox(height: 10),
                OutlinedButton.icon(
                  style: OutlinedButton.styleFrom(
                    foregroundColor: Stone.danger,
                    side: BorderSide(color: Stone.danger.withValues(alpha: .4)),
                  ),
                  icon: const Icon(Icons.delete_outline, size: 18),
                  label: Text(tr('Удалить группу и переписку')),
                  onPressed: () => _delete(context, g),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}
