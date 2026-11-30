// Список переписок. На широком экране (Windows) — список слева, чат справа.

import 'package:material_ui/material_ui.dart';

import '../backdrop.dart';
import '../model.dart';
import '../theme.dart';
import 'bridges.dart';
import 'chat.dart';
import 'devices.dart';
import 'group.dart';
import 'invite.dart';
import 'settings.dart';
import '../i18n.dart';

class ChatsScreen extends StatefulWidget {
  const ChatsScreen({super.key});

  @override
  State<ChatsScreen> createState() => _ChatsScreenState();
}

class _ChatsScreenState extends State<ChatsScreen> {
  String? _selected;

  static const _wide = 760.0;

  void _open(BuildContext context, String id, bool wide) {
    if (wide) {
      setState(() => _selected = id);
    } else {
      Navigator.of(context).push(MaterialPageRoute(builder: (_) => ChatScreen(contactId: id)));
    }
  }

  Future<void> _invite(BuildContext context, bool wide) async {
    final id = await Navigator.of(context).push<String>(MaterialPageRoute(builder: (_) => const InviteScreen()));
    if (id != null && context.mounted) _open(context, id, wide);
  }

  Future<void> _accept(BuildContext context, bool wide) async {
    final id = await Navigator.of(context).push<String>(MaterialPageRoute(builder: (_) => const AcceptScreen()));
    if (id != null && context.mounted) _open(context, id, wide);
  }

  Future<void> _newGroup(BuildContext context, bool wide) async {
    final id = await createGroupDialog(context);
    if (id != null && context.mounted) _open(context, id, wide);
  }

  @override
  Widget build(BuildContext context) {
    final model = OpalScope.of(context);
    return LayoutBuilder(
      builder: (context, box) {
        final wide = box.maxWidth >= _wide;
        // Удалённый контакт не остаётся открытым справа.
        if (_selected != null && model.chatName(_selected!) == null) _selected = null;
        final list = _ChatList(
          selected: wide ? _selected : null,
          onOpen: (id) => _open(context, id, wide),
          onInvite: () => _invite(context, wide),
          onAccept: () => _accept(context, wide),
          onGroup: () => _newGroup(context, wide),
        );
        if (!wide) return Backdrop(child: list);
        return Backdrop(
          child: Row(
            children: [
              SizedBox(width: 340, child: list),
              const VerticalDivider(width: 1),
              Expanded(
                child: _selected == null
                    ? const _Empty()
                    : ChatScreen(key: ValueKey(_selected), contactId: _selected!, embedded: true),
              ),
            ],
          ),
        );
      },
    );
  }
}

class _ChatList extends StatelessWidget {
  const _ChatList({
    required this.selected,
    required this.onOpen,
    required this.onInvite,
    required this.onAccept,
    required this.onGroup,
  });
  final String? selected;
  final ValueChanged<String> onOpen;
  final VoidCallback onInvite;
  final VoidCallback onAccept;
  final VoidCallback onGroup;

  @override
  Widget build(BuildContext context) {
    final model = OpalScope.of(context);
    final nobody = model.contacts.isEmpty && model.pending.isEmpty && model.groups.isEmpty && model.groupInvites.isEmpty;
    return Scaffold(
      backgroundColor: Colors.transparent,
      appBar: AppBar(
        titleSpacing: 20,
        title: Row(
          children: [
            OpalText(tr('Опал'), style: TextStyle(fontSize: 22, fontWeight: FontWeight.w600, letterSpacing: .5)),
            const SizedBox(width: 14),
            Flexible(child: NetBadge(net: model.net)),
          ],
        ),
        actions: [
          if (model.storeKind == 2)
            IconButton(tooltip: tr('Закрыть на замок'), icon: const Icon(Icons.lock_outline), onPressed: model.lock),
          IconButton(
            tooltip: tr('Настройки'),
            icon: const Icon(Icons.tune),
            onPressed: () => Navigator.of(context).push(MaterialPageRoute(builder: (_) => const SettingsScreen())),
          ),
          const SizedBox(width: 6),
        ],
      ),
      body: Column(
        children: [
          if (model.netHint != null) _NetHintCard(hint: model.netHint!),
          Expanded(
            child: nobody && !model.devices.main
                ? const _FromMain()
                : nobody
                ? _Welcome(onInvite: onInvite, onAccept: onAccept)
                : ListView(
                    padding: const EdgeInsets.only(bottom: 96),
                    children: [
                      for (final i in model.groupInvites) GroupInviteTile(invite: i, onJoined: onOpen),
                      for (final x in model.chats)
                        switch (x) {
                          Contact c => _ChatTile(
                            id: c.id,
                            name: c.name,
                            addedAt: c.addedAt,
                            waiting: c.waiting,
                            selected: c.id == selected,
                            onTap: () => onOpen(c.id),
                          ),
                          Group g => _ChatTile(
                            id: g.id,
                            name: g.name,
                            addedAt: g.addedAt,
                            group: g,
                            selected: g.id == selected,
                            onTap: () => onOpen(g.id),
                          ),
                          _ => const SizedBox(),
                        },
                      if (model.pending.isNotEmpty) ...[
                        Padding(
                          padding: EdgeInsets.fromLTRB(20, 20, 20, 6),
                          child: Text(tr('ЖДУТ ОТВЕТА'), style: TextStyle(color: Stone.faint, fontSize: 12, letterSpacing: 1.2)),
                        ),
                        for (final p in model.pending) _PendingTile(pending: p),
                      ],
                    ],
                  ),
          ),
        ],
      ),
      // Приглашать и создавать группы — только на главном устройстве.
      floatingActionButton: nobody || !model.devices.main
          ? null
          : _NewButtons(onInvite: onInvite, onAccept: onAccept, onGroup: model.contacts.isEmpty ? null : onGroup),
    );
  }
}

/// Почему нет связи и что делать. Нажатие — к мостам.
class _NetHintCard extends StatelessWidget {
  const _NetHintCard({required this.hint});
  final NetHint hint;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.fromLTRB(12, 4, 12, 8),
    child: Material(
      color: Stone.graphite2,
      borderRadius: BorderRadius.circular(12),
      child: InkWell(
        borderRadius: BorderRadius.circular(12),
        onTap: () => Navigator.of(context).push(MaterialPageRoute<void>(builder: (_) => const BridgesScreen())),
        child: Padding(
          padding: const EdgeInsets.all(14),
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Icon(hint == NetHint.vpn ? Icons.vpn_lock_outlined : Icons.alt_route, size: 20, color: Stone.muted),
              const SizedBox(width: 12),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(hint.title, style: const TextStyle(fontWeight: FontWeight.w600)),
                    const SizedBox(height: 4),
                    Text(hint.text, style: const TextStyle(color: Stone.muted, fontSize: 13, height: 1.4)),
                  ],
                ),
              ),
            ],
          ),
        ),
      ),
    ),
  );
}

/// Статус связи: тусклый / молочный / переливается.
class NetBadge extends StatelessWidget {
  const NetBadge({super.key, required this.net});
  final NetState net;

  @override
  Widget build(BuildContext context) {
    return Tooltip(
      message: switch (net.luster) {
        Luster.play => tr('Связь через Tor есть — сообщения уходят'),
        Luster.milky => tr('Подключаемся к Tor. Сообщения встанут в очередь и уйдут сами'),
        Luster.dull => tr('Связи нет. Сообщения ждут в очереди'),
      },
      // Нажатие — к мостам: туда идут, когда Tor не подключается.
      child: InkWell(
        borderRadius: BorderRadius.circular(8),
        onTap: () => Navigator.of(context).push(MaterialPageRoute<void>(builder: (_) => const BridgesScreen())),
        child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          StoneDot(luster: net.luster),
          const SizedBox(width: 8),
          Flexible(
            child: Text(
              net.detail == null ? net.label : '${net.label} · ${net.detail}',
              overflow: TextOverflow.ellipsis,
              style: const TextStyle(fontSize: 13, color: Stone.muted),
            ),
          ),
        ],
      ),
      ),
    );
  }
}

class Avatar extends StatelessWidget {
  const Avatar({super.key, required this.name, this.size = 44, this.group = false});
  final String name;
  final double size;

  /// Группа: вместо буквы — значок людей.
  final bool group;

  @override
  Widget build(BuildContext context) {
    final tint = Stone.play[name.runes.fold<int>(0, (a, r) => a + r) % Stone.play.length];
    final letter = name.trim().isEmpty ? '?' : String.fromCharCode(name.trim().runes.first).toUpperCase();
    return Container(
      width: size,
      height: size,
      alignment: Alignment.center,
      decoration: BoxDecoration(
        shape: BoxShape.circle,
        color: Stone.graphite2,
        border: Border.all(color: tint.withValues(alpha: .55), width: 1.4),
      ),
      child: group
          ? Icon(Icons.groups_2_outlined, size: size * .5, color: tint)
          : Text(
              letter,
              style: TextStyle(fontSize: size * .4, color: tint, fontWeight: FontWeight.w600),
            ),
    );
  }
}

/// Строка переписки: контакт или группа.
class _ChatTile extends StatelessWidget {
  const _ChatTile({
    required this.id,
    required this.name,
    required this.addedAt,
    required this.selected,
    required this.onTap,
    this.group,
    this.waiting = false,
  });
  final String id;
  final String name;
  final int addedAt;
  final Group? group;
  final bool waiting;
  final bool selected;
  final VoidCallback onTap;

  /// Долгое нажатие (или правая кнопка): закрепить наверху или открепить.
  Future<void> _menu(BuildContext context, OpalModel model, bool pinned) async {
    final on = await showModalBottomSheet<bool>(
      context: context,
      backgroundColor: Stone.graphite2,
      showDragHandle: true,
      builder: (context) => SafeArea(
        child: ListTile(
          leading: Icon(pinned ? Icons.push_pin_outlined : Icons.push_pin_rounded),
          title: Text(pinned ? tr('Открепить') : tr('Закрепить наверху')),
          onTap: () => Navigator.of(context).pop(!pinned),
        ),
      ),
    );
    if (on == null) return;
    try {
      await model.setPinned(id, on);
    } catch (e) {
      if (context.mounted) ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(humanError(e))));
    }
  }

  String _empty() {
    final g = group;
    if (g == null) return waiting ? tr('ждём, пока собеседник отзовётся') : tr('Новый контакт');
    if (g.joining) return tr('Ждём, пока создатель добавит вас');
    if (g.left) return tr('Вы больше не в группе');
    return tr('Участников: {n}', {'n': g.members.length});
  }

  @override
  Widget build(BuildContext context) {
    final model = OpalScope.of(context);
    final last = model.last[id];
    final unread = model.unread[id] ?? 0;
    final draft = model.drafts[id];
    final pinned = model.isPinned(id);
    return Material(
      color: selected ? Stone.graphite2 : Colors.transparent,
      child: InkWell(
        onTap: onTap,
        onLongPress: () => _menu(context, model, pinned),
        onSecondaryTap: () => _menu(context, model, pinned),
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 10),
          child: Row(
            children: [
              Avatar(name: name, group: group != null),
              const SizedBox(width: 14),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      name,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: const TextStyle(fontSize: 16),
                    ),
                    const SizedBox(height: 3),
                    if (draft != null && !selected)
                      Text.rich(
                        TextSpan(children: [
                          TextSpan(text: tr('Черновик: '), style: const TextStyle(color: Stone.danger)),
                          TextSpan(text: draft.replaceAll(RegExp(r'\s+'), ' ')),
                        ]),
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: const TextStyle(fontSize: 13.5, color: Stone.muted),
                      )
                    else
                      Text(
                        last == null ? _empty() : last.previewIn(group),
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(fontSize: 13.5, color: unread > 0 ? Stone.text : Stone.muted),
                      ),
                  ],
                ),
              ),
              const SizedBox(width: 10),
              Column(
                crossAxisAlignment: CrossAxisAlignment.end,
                children: [
                  Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      if (pinned) ...[
                        const Icon(Icons.push_pin_rounded, size: 12, color: Stone.faint),
                        const SizedBox(width: 3),
                      ],
                      Text(
                        shortTime(last?.at ?? addedAt),
                        style: const TextStyle(fontSize: 12, color: Stone.faint),
                      ),
                    ],
                  ),
                  const SizedBox(height: 6),
                  if (unread > 0)
                    Container(
                      padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 2),
                      decoration: BoxDecoration(gradient: Stone.gradient, borderRadius: BorderRadius.circular(10)),
                      child: Text(
                        '$unread',
                        style: const TextStyle(fontSize: 12, color: Stone.graphite0, fontWeight: FontWeight.w700),
                      ),
                    )
                  else if (last != null && last.outgoing)
                    DeliveryIcon(state: last.state, size: 15)
                  else
                    const SizedBox(height: 18),
                ],
              ),
            ],
          ),
        ),
      ),
    );
  }
}

class _PendingTile extends StatelessWidget {
  const _PendingTile({required this.pending});
  final Pending pending;

  @override
  Widget build(BuildContext context) {
    return ListTile(
      contentPadding: const EdgeInsets.symmetric(horizontal: 20),
      leading: const Icon(Icons.hourglass_top_rounded, size: 22),
      title: Text(pending.name),
      subtitle: Text(
        tr('приглашение действует до {date} {time}', {'date': shortTime(pending.expiresAt), 'time': clock(pending.expiresAt)}),
        style: const TextStyle(color: Stone.faint, fontSize: 12.5),
      ),
    );
  }
}

class _NewButtons extends StatelessWidget {
  const _NewButtons({required this.onInvite, required this.onAccept, required this.onGroup});
  final VoidCallback onInvite;
  final VoidCallback onAccept;

  /// null — контактов нет, звать в группу некого.
  final VoidCallback? onGroup;

  @override
  Widget build(BuildContext context) {
    return Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        if (onGroup != null) ...[
          FloatingActionButton.small(
            heroTag: 'group',
            tooltip: tr('Новая группа'),
            backgroundColor: Stone.graphite3,
            foregroundColor: Stone.text,
            onPressed: onGroup,
            child: const Icon(Icons.group_add_outlined),
          ),
          const SizedBox(width: 12),
        ],
        FloatingActionButton.small(
          heroTag: 'accept',
          tooltip: tr('У меня есть приглашение'),
          backgroundColor: Stone.graphite3,
          foregroundColor: Stone.text,
          onPressed: onAccept,
          child: const Icon(Icons.link),
        ),
        const SizedBox(width: 12),
        FloatingActionButton.extended(
          heroTag: 'invite',
          backgroundColor: Stone.milk,
          foregroundColor: Stone.graphite0,
          onPressed: onInvite,
          icon: const Icon(Icons.qr_code_2),
          label: Text(tr('Пригласить')),
        ),
      ],
    );
  }
}

class _Welcome extends StatelessWidget {
  const _Welcome({required this.onInvite, required this.onAccept});
  final VoidCallback onInvite;
  final VoidCallback onAccept;

  @override
  Widget build(BuildContext context) {
    return Center(
      child: SingleChildScrollView(
        padding: const EdgeInsets.all(28),
        child: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 320),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              const Icon(Icons.diversity_1_outlined, size: 44, color: Stone.faint),
              const SizedBox(height: 16),
              Text(
                tr('Пока никого'),
                textAlign: TextAlign.center,
                style: TextStyle(fontSize: 18, fontWeight: FontWeight.w600),
              ),
              const SizedBox(height: 8),
              Text(
                tr('В Опале нет поиска людей. Пригласите человека: покажите ему QR-код или передайте ссылку.'),
                textAlign: TextAlign.center,
                style: TextStyle(color: Stone.muted, height: 1.4),
              ),
              const SizedBox(height: 24),
              FilledButton.icon(
                onPressed: onInvite,
                icon: const Icon(Icons.qr_code_2),
                label: Text(tr('Пригласить')),
              ),
              const SizedBox(height: 10),
              OutlinedButton.icon(
                onPressed: onAccept,
                icon: const Icon(Icons.link),
                label: Text(tr('У меня есть приглашение')),
              ),
              const SizedBox(height: 18),
              TextButton.icon(
                onPressed: () => Navigator.of(context).push(MaterialPageRoute<void>(builder: (_) => const ShowLinkScreen())),
                icon: const Icon(Icons.devices_outlined, size: 18),
                label: Text(tr('Опал уже есть на телефоне? Привязать')),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

/// Связанное устройство без чатов: всё придёт с главного.
class _FromMain extends StatelessWidget {
  const _FromMain();

  @override
  Widget build(BuildContext context) => Center(
    child: Padding(
      padding: const EdgeInsets.all(28),
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 320),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            const Icon(Icons.devices_outlined, size: 44, color: Stone.faint),
            const SizedBox(height: 16),
            Text(
              tr('Устройство привязано'),
              textAlign: TextAlign.center,
              style: const TextStyle(fontSize: 18, fontWeight: FontWeight.w600),
            ),
            const SizedBox(height: 8),
            Text(
              tr('Контакты и группы придут с главного устройства. Новых людей приглашайте с него.'),
              textAlign: TextAlign.center,
              style: TextStyle(color: Stone.muted, height: 1.4),
            ),
          ],
        ),
      ),
    ),
  );
}

class _Empty extends StatelessWidget {
  const _Empty();

  @override
  Widget build(BuildContext context) => Scaffold(
    backgroundColor: Colors.transparent,
    body: Center(
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          Opacity(opacity: .35, child: OpalMark(size: 88)),
          SizedBox(height: 14),
          Text(tr('Выберите переписку'), style: TextStyle(color: Stone.faint)),
        ],
      ),
    ),
  );
}

/// Значок доставки исходящего.
class DeliveryIcon extends StatelessWidget {
  const DeliveryIcon({super.key, required this.state, this.size = 14});
  final Delivery state;
  final double size;

  @override
  Widget build(BuildContext context) => switch (state) {
    Delivery.sending => Tooltip(
      message: tr('В очереди — уйдёт, как только будет связь'),
      child: Icon(Icons.schedule, size: size, color: Stone.faint),
    ),
    Delivery.sent => Tooltip(
      message: tr('Доставлено на релей'),
      child: Icon(Icons.done, size: size, color: Stone.blue),
    ),
    Delivery.failed => Tooltip(
      message: tr('Не удалось отправить за неделю'),
      child: Icon(Icons.error_outline, size: size, color: Stone.danger),
    ),
    Delivery.received => const SizedBox(),
  };
}
