// Поиск по одной переписке. Ищет движок — в расшифрованном хранилище на этом
// устройстве; на релеи и в сеть ничего не уходит.

import 'dart:async';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../backdrop.dart';
import '../model.dart';
import '../theme.dart';
import '../i18n.dart';

class SearchScreen extends StatefulWidget {
  const SearchScreen({super.key, required this.contactId});
  final String contactId;

  @override
  State<SearchScreen> createState() => _SearchScreenState();
}

class _SearchScreenState extends State<SearchScreen> {
  final _query = TextEditingController();
  Timer? _wait;
  List<Msg> _found = const [];
  String _shown = '';
  bool _busy = false;

  @override
  void dispose() {
    _wait?.cancel();
    _query.dispose();
    super.dispose();
  }

  void _changed(String _) {
    _wait?.cancel();
    _wait = Timer(const Duration(milliseconds: 250), _run);
  }

  Future<void> _run() async {
    final q = _query.text.trim();
    if (q.isEmpty) {
      setState(() {
        _found = const [];
        _shown = '';
      });
      return;
    }
    setState(() => _busy = true);
    try {
      final list = await OpalScope.read(context).engine.call('search', {'contact': widget.contactId, 'query': q}) as List;
      if (!mounted || _query.text.trim() != q) return;
      setState(() {
        _found = list.map((j) => Msg.fromJson(j as Map<String, dynamic>)).toList();
        _shown = q;
      });
    } catch (e) {
      if (mounted) ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(humanError(e))));
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _copy(Msg m) async {
    if (m.text.isEmpty) return;
    await Clipboard.setData(ClipboardData(text: m.text));
    if (mounted) ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(tr('Текст скопирован'))));
  }

  @override
  Widget build(BuildContext context) {
    final peer = OpalScope.of(context).contact(widget.contactId)?.name ?? '';
    return Backdrop(
      depth: Depth.deep,
      child: Scaffold(
        backgroundColor: Colors.transparent,
        appBar: AppBar(
          titleSpacing: 0,
          title: TextField(
            controller: _query,
            autofocus: true,
            enableIMEPersonalizedLearning: false,
            onChanged: _changed,
            onSubmitted: (_) => _run(),
            decoration: InputDecoration(
              hintText: tr('Поиск в переписке'),
              border: InputBorder.none,
              enabledBorder: InputBorder.none,
              focusedBorder: InputBorder.none,
              filled: false,
            ),
          ),
          actions: [
            if (_busy)
              const Padding(
                padding: EdgeInsets.all(16),
                child: SizedBox(width: 20, height: 20, child: CircularProgressIndicator(strokeWidth: 2.2)),
              ),
            const SizedBox(width: 6),
          ],
        ),
        body: _body(peer),
      ),
    );
  }

  Widget _body(String peer) {
    if (_shown.isEmpty) {
      return Center(
        child: Padding(
          padding: const EdgeInsets.all(32),
          child: Text(
            tr('Ищем по тексту, подписям и именам файлов — только на этом устройстве'),
            textAlign: TextAlign.center,
            style: const TextStyle(color: Stone.faint, height: 1.4),
          ),
        ),
      );
    }
    if (_found.isEmpty) {
      return Center(child: Text(tr('Ничего не нашлось'), style: const TextStyle(color: Stone.faint)));
    }
    return ListView.separated(
      padding: const EdgeInsets.symmetric(vertical: 8),
      itemCount: _found.length,
      separatorBuilder: (_, _) => const Divider(height: 1, indent: 20, endIndent: 20, color: Stone.line),
      itemBuilder: (context, i) {
        final m = _found[i];
        final who = m.outgoing ? tr('Вы') : peer;
        final file = m.media?.kind == MediaKind.file ? m.media!.name : '';
        final line = [file, m.text].where((s) => s.isNotEmpty).join(' · ');
        return ListTile(
          onTap: () => _copy(m),
          title: Text.rich(_marked(line, _shown), maxLines: 4, overflow: TextOverflow.ellipsis),
          subtitle: Text('$who · ${shortTime(m.at)}', style: const TextStyle(fontSize: 12, color: Stone.faint)),
        );
      },
    );
  }

  /// Текст с подсвеченными совпадениями (без учёта регистра).
  static TextSpan _marked(String text, String query) {
    final lower = text.toLowerCase();
    final q = query.toLowerCase();
    final spans = <TextSpan>[];
    var at = 0;
    // toLowerCase может менять длину у редких букв — тогда просто без подсветки.
    if (lower.length == text.length) {
      while (true) {
        final i = lower.indexOf(q, at);
        if (i < 0) break;
        if (i > at) spans.add(TextSpan(text: text.substring(at, i)));
        spans.add(
          TextSpan(
            text: text.substring(i, i + q.length),
            style: const TextStyle(color: Stone.blue, fontWeight: FontWeight.w600),
          ),
        );
        at = i + q.length;
      }
    }
    spans.add(TextSpan(text: text.substring(at)));
    return TextSpan(style: const TextStyle(fontSize: 14.5, height: 1.35), children: spans);
  }
}
