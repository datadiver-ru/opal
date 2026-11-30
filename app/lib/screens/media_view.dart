// Фото, видео и файлы в переписке: картинка в пузыре, просмотр на весь экран,
// подтверждение перед отправкой, сохранение файла.

import 'dart:io';
import 'dart:ui' as ui;

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../media.dart';
import '../model.dart';
import '../theme.dart';
import '../voice.dart';
import '../i18n.dart';

/// Загружает файл сообщения (JPEG или MP4) у движка; null — ещё не пришёл.
typedef MediaLoader = Future<Uint8List?> Function(int seq);

/// Картинка в пузыре. Пока файл не пришёл — размытая миниатюра и ход загрузки.
class MediaContent extends StatefulWidget {
  const MediaContent({super.key, required this.msg, required this.load, required this.width});
  final Msg msg;
  final MediaLoader load;
  final double width;

  @override
  State<MediaContent> createState() => _MediaContentState();
}

class _MediaContentState extends State<MediaContent> {
  Future<Uint8List?>? _full;

  MediaInfo get _m => widget.msg.media!;

  @override
  Widget build(BuildContext context) {
    final m = _m;
    final photo = m.kind == MediaKind.photo;
    // Фото подгружаем, как только оно пришло целиком; видео — только по нажатию.
    if (photo && m.complete) _full ??= widget.load(widget.msg.seq);
    final aspect = m.aspect.clamp(.6, 1.8);
    return GestureDetector(
      onTap: _open,
      child: ClipRRect(
        borderRadius: BorderRadius.circular(12),
        child: SizedBox(
          width: widget.width,
          height: widget.width / aspect,
          child: Stack(
            fit: StackFit.expand,
            children: [
              _thumb(blur: photo),
              if (_full != null)
                FutureBuilder<Uint8List?>(
                  future: _full,
                  builder: (context, s) => s.data == null
                      ? const SizedBox.shrink()
                      : Image.memory(s.data!, fit: BoxFit.cover, gaplessPlayback: true),
                ),
              if (!photo && m.complete && widget.msg.sending == null)
                const Center(child: _Round(child: Icon(Icons.play_arrow_rounded, size: 34, color: Colors.white))),
              if (!m.complete || widget.msg.sending != null) Center(child: _Progress(msg: widget.msg)),
              if (!photo)
                Positioned(
                  left: 8,
                  bottom: 8,
                  child: _Chip(text: m.durationMs > 0 ? '${duration(m.durationMs)} · ${fileSize(m.size)}' : fileSize(m.size)),
                ),
            ],
          ),
        ),
      ),
    );
  }

  Widget _thumb({required bool blur}) {
    final t = _m.thumb;
    if (t.isEmpty) return const ColoredBox(color: Stone.graphite1);
    final img = Image.memory(t, fit: BoxFit.cover, gaplessPlayback: true, filterQuality: FilterQuality.medium);
    // Миниатюра фото крошечная — размываем, чтобы не было «кубиков».
    return blur ? ImageFiltered(imageFilter: ui.ImageFilter.blur(sigmaX: 8, sigmaY: 8), child: img) : img;
  }

  Future<void> _open() async {
    final m = _m;
    final messenger = ScaffoldMessenger.of(context);
    if (!m.complete) {
      messenger.showSnackBar(SnackBar(content: Text(tr('Ещё загружается: {percent}%', {'percent': (m.have * 100 / m.chunks).floor()}))));
      return;
    }
    if (m.kind == MediaKind.video && !MediaPicker.videos) {
      messenger.showSnackBar(SnackBar(content: Text(tr('Видео пока смотрится только в Опале на телефоне'))));
      return;
    }
    final bytes = m.kind == MediaKind.photo ? await (_full ??= widget.load(widget.msg.seq)) : await widget.load(widget.msg.seq);
    if (!mounted) return;
    if (bytes == null) {
      messenger.showSnackBar(SnackBar(content: Text(tr('Файл недоступен'))));
      return;
    }
    if (m.kind == MediaKind.video) {
      await MediaPicker.playVideo(bytes);
    } else {
      await Navigator.of(context).push(
        PageRouteBuilder<void>(
          opaque: false,
          barrierColor: Colors.black,
          pageBuilder: (_, _, _) => PhotoViewer(bytes: bytes, caption: widget.msg.text),
          transitionsBuilder: (_, a, _, child) => FadeTransition(opacity: a, child: child),
        ),
      );
    }
  }
}

class _Progress extends StatelessWidget {
  const _Progress({required this.msg});
  final Msg msg;

  @override
  Widget build(BuildContext context) {
    final m = msg.media!;
    final v = msg.sending ?? (m.chunks == 0 ? 0.0 : m.have / m.chunks);
    return _Round(
      child: Stack(
        alignment: Alignment.center,
        children: [
          SizedBox(
            width: 40,
            height: 40,
            child: CircularProgressIndicator(value: v == 0 ? null : v, strokeWidth: 3, color: Colors.white, backgroundColor: Colors.white24),
          ),
          Text('${(v * 100).floor()}%', style: const TextStyle(fontSize: 11, color: Colors.white)),
        ],
      ),
    );
  }
}

class _Round extends StatelessWidget {
  const _Round({required this.child});
  final Widget child;

  @override
  Widget build(BuildContext context) => Container(
    width: 56,
    height: 56,
    alignment: Alignment.center,
    decoration: const BoxDecoration(color: Color(0x88000000), shape: BoxShape.circle),
    child: child,
  );
}

class _Chip extends StatelessWidget {
  const _Chip({required this.text});
  final String text;

  @override
  Widget build(BuildContext context) => Container(
    padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 3),
    decoration: BoxDecoration(color: const Color(0x99000000), borderRadius: BorderRadius.circular(8)),
    child: Text(text, style: const TextStyle(fontSize: 11.5, color: Colors.white)),
  );
}

/// Фото на весь экран: щипок — увеличить; касание, крестик или Esc — закрыть.
class PhotoViewer extends StatelessWidget {
  const PhotoViewer({super.key, required this.bytes, required this.caption});
  final Uint8List bytes;
  final String caption;

  @override
  Widget build(BuildContext context) => CallbackShortcuts(
    bindings: {const SingleActivator(LogicalKeyboardKey.escape): () => Navigator.of(context).pop()},
    child: Focus(autofocus: true, child: _body(context)),
  );

  Widget _body(BuildContext context) => Scaffold(
    backgroundColor: Colors.black,
    body: Stack(
      children: [
        Positioned.fill(
          child: GestureDetector(
            onTap: () => Navigator.of(context).pop(),
            child: InteractiveViewer(maxScale: 6, child: Center(child: Image.memory(bytes, fit: BoxFit.contain))),
          ),
        ),
        SafeArea(
          child: Align(
            alignment: Alignment.topLeft,
            child: Padding(
              padding: const EdgeInsets.all(12),
              child: Material(
                color: const Color(0x88000000),
                shape: const CircleBorder(),
                child: IconButton(
                  tooltip: tr('Закрыть'),
                  iconSize: 26,
                  icon: const Icon(Icons.close_rounded, color: Colors.white),
                  onPressed: () => Navigator.of(context).pop(),
                ),
              ),
            ),
          ),
        ),
        if (caption.isNotEmpty)
          Align(
            alignment: Alignment.bottomCenter,
            child: SafeArea(
              child: Container(
                margin: const EdgeInsets.all(16),
                padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 10),
                decoration: BoxDecoration(color: const Color(0xAA000000), borderRadius: BorderRadius.circular(12)),
                child: Text(caption, style: const TextStyle(color: Colors.white, fontSize: 15, height: 1.35)),
              ),
            ),
          ),
      ],
    ),
  );
}

/// Перед отправкой: предпросмотр, подпись и честное «что будет удалено».
/// Возвращает подпись (может быть пустой) или null — передумали.
Future<String?> confirmMedia(BuildContext context, PickedMedia p) async {
  final preview = p.isPhoto
      ? await MediaPicker.image(p.data, p.width, p.height)
      : p.thumb == null
      ? null
      : await MediaPicker.image(p.thumb!, p.thumbWidth, p.thumbHeight);
  if (!context.mounted) {
    preview?.dispose();
    return null;
  }
  final caption = TextEditingController();
  try {
    return await showModalBottomSheet<String>(
      context: context,
      isScrollControlled: true,
      backgroundColor: Stone.graphite2,
      showDragHandle: true,
      builder: (context) => Padding(
        padding: EdgeInsets.only(bottom: MediaQuery.of(context).viewInsets.bottom),
        child: SafeArea(
          child: Padding(
            padding: const EdgeInsets.fromLTRB(20, 0, 20, 16),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                ConstrainedBox(
                  constraints: BoxConstraints(maxHeight: MediaQuery.of(context).size.height * .45),
                  child: ClipRRect(
                    borderRadius: BorderRadius.circular(12),
                    child: preview == null
                        ? const SizedBox(height: 120, child: Center(child: Icon(Icons.movie_outlined, size: 48, color: Stone.muted)))
                        : RawImage(image: preview, fit: BoxFit.contain),
                  ),
                ),
                const SizedBox(height: 12),
                Row(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    const Icon(Icons.shield_outlined, size: 18, color: Stone.green),
                    const SizedBox(width: 8),
                    Expanded(
                      child: Text(
                        p.isPhoto
                            ? tr('Уйдёт новая копия фото: без места съёмки, даты, модели телефона и других метаданных.')
                            : tr('Видео сжато до 720p, место съёмки, дата и модель телефона удалены. '
                                  '{size} через Tor — это может занять несколько минут.', {'size': fileSize(p.data.length)}),
                        style: const TextStyle(fontSize: 13, color: Stone.muted, height: 1.4),
                      ),
                    ),
                  ],
                ),
                const SizedBox(height: 12),
                TextField(
                  controller: caption,
                  enableIMEPersonalizedLearning: false,
                  autofocus: Platform.isWindows,
                  minLines: 1,
                  maxLines: 4,
                  maxLength: 1000,
                  textCapitalization: TextCapitalization.sentences,
                  decoration: InputDecoration(hintText: tr('Подпись'), counterText: ''),
                  onSubmitted: (v) => Navigator.of(context).pop(v),
                ),
                const SizedBox(height: 12),
                FilledButton.icon(
                  icon: const Icon(Icons.arrow_upward_rounded),
                  label: Text(tr('Отправить')),
                  onPressed: () => Navigator.of(context).pop(caption.text),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  } finally {
    caption.dispose();
    preview?.dispose();
  }
}

/// Файл в пузыре: значок, имя, размер. Нажатие — «Сохранить как».
/// Голосовое: кнопка «играть/стоп», «волна» с ходом проигрывания и длительность.
class VoiceContent extends StatefulWidget {
  const VoiceContent({super.key, required this.msg, required this.wav});
  final Msg msg;

  /// WAV для проигрывания (ядро раскодирует голосовое).
  final MediaLoader wav;

  @override
  State<VoiceContent> createState() => _VoiceContentState();
}

class _VoiceContentState extends State<VoiceContent> {
  bool _loading = false;

  String get _key => '${widget.msg.contact}:${widget.msg.seq}';

  @override
  void initState() {
    super.initState();
    VoicePlayer.instance.addListener(_changed);
  }

  @override
  void dispose() {
    VoicePlayer.instance.removeListener(_changed);
    super.dispose();
  }

  void _changed() {
    if (mounted) setState(() {});
  }

  Future<void> _toggle() async {
    final p = VoicePlayer.instance;
    if (p.playing == _key) {
      await p.stop();
      return;
    }
    setState(() => _loading = true);
    try {
      final wav = await widget.wav(widget.msg.seq);
      if (wav == null) {
        if (mounted) ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(tr('Не удалось открыть голосовое'))));
        return;
      }
      await p.play(_key, wav, Duration(milliseconds: widget.msg.media!.durationMs));
    } finally {
      if (mounted) setState(() => _loading = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final m = widget.msg.media!;
    final p = VoicePlayer.instance;
    final busy = !m.complete || widget.msg.sending != null;
    final v = widget.msg.sending ?? (m.chunks == 0 ? 0.0 : m.have / m.chunks);
    final playing = p.playing == _key;
    final length = Duration(milliseconds: m.durationMs);
    return Padding(
      padding: const EdgeInsets.fromLTRB(6, 6, 10, 0),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          Material(
            color: Stone.blue.withValues(alpha: .16),
            shape: const CircleBorder(),
            clipBehavior: Clip.antiAlias,
            child: InkWell(
              onTap: busy || _loading ? null : _toggle,
              child: SizedBox(
                width: 42,
                height: 42,
                child: busy || _loading
                    ? Padding(
                        padding: const EdgeInsets.all(9),
                        child: CircularProgressIndicator(value: _loading || v == 0 ? null : v, strokeWidth: 2.4),
                      )
                    : Icon(playing ? Icons.stop_rounded : Icons.play_arrow_rounded, color: Stone.blue, size: 26),
              ),
            ),
          ),
          const SizedBox(width: 10),
          SizedBox(
            width: 150,
            height: 30,
            child: CustomPaint(painter: _Wave(m.thumb, playing ? p.progress(_key) : 0)),
          ),
          const SizedBox(width: 10),
          Text(
            voiceClock(playing ? p.position(_key) : length),
            style: const TextStyle(fontSize: 12.5, color: Stone.muted, fontFeatures: [ui.FontFeature.tabularFigures()]),
          ),
        ],
      ),
    );
  }
}

/// Столбики громкости; проигранная часть — синяя.
class _Wave extends CustomPainter {
  _Wave(this.bars, this.progress);
  final List<int> bars;
  final double progress;

  @override
  void paint(Canvas canvas, Size size) {
    final list = bars.isEmpty ? List.filled(48, 80) : bars;
    final w = size.width / list.length;
    final played = Paint()..color = Stone.blue;
    final rest = Paint()..color = Stone.muted.withValues(alpha: .55);
    for (var i = 0; i < list.length; i++) {
      final h = (list[i] / 255 * size.height).clamp(3.0, size.height);
      final x = i * w + w * .2;
      final r = RRect.fromRectAndRadius(Rect.fromLTWH(x, (size.height - h) / 2, w * .6, h), const Radius.circular(2));
      canvas.drawRRect(r, (i + .5) / list.length <= progress ? played : rest);
    }
  }

  @override
  bool shouldRepaint(_Wave old) => old.progress != progress || old.bars != bars;
}

class FileContent extends StatefulWidget {
  const FileContent({super.key, required this.msg, required this.load});
  final Msg msg;
  final MediaLoader load;

  @override
  State<FileContent> createState() => _FileContentState();
}

class _FileContentState extends State<FileContent> {
  bool _saving = false;

  @override
  Widget build(BuildContext context) {
    final m = widget.msg.media!;
    final busy = !m.complete || widget.msg.sending != null;
    final v = widget.msg.sending ?? (m.chunks == 0 ? 0.0 : m.have / m.chunks);
    final percent = (v * 100).floor();
    final size = fileSize(m.size);
    final status = busy ? '$size · $percent%' : size;
    return InkWell(
      onTap: busy || _saving ? null : _save,
      borderRadius: BorderRadius.circular(12),
      child: Padding(
        padding: const EdgeInsets.fromLTRB(8, 8, 12, 4),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            Container(
              width: 44,
              height: 44,
              alignment: Alignment.center,
              decoration: BoxDecoration(color: Stone.blue.withValues(alpha: .14), shape: BoxShape.circle),
              child: busy || _saving
                  ? SizedBox(
                      width: 26,
                      height: 26,
                      child: CircularProgressIndicator(value: _saving || v == 0 ? null : v, strokeWidth: 2.6),
                    )
                  : const Icon(Icons.insert_drive_file_outlined, color: Stone.blue),
            ),
            const SizedBox(width: 10),
            Flexible(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                mainAxisSize: MainAxisSize.min,
                children: [
                  Text(
                    m.name.isEmpty ? tr('Файл') : m.name,
                    maxLines: 2,
                    overflow: TextOverflow.ellipsis,
                    style: const TextStyle(fontSize: 14.5, fontWeight: FontWeight.w500),
                  ),
                  const SizedBox(height: 2),
                  Text(status, style: const TextStyle(fontSize: 12, color: Stone.muted)),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }

  Future<void> _save() async {
    final m = widget.msg.media!;
    final messenger = ScaffoldMessenger.of(context);
    setState(() => _saving = true);
    try {
      final bytes = await widget.load(widget.msg.seq);
      if (bytes == null) {
        messenger.showSnackBar(SnackBar(content: Text(tr('Файл недоступен'))));
        return;
      }
      try {
        final ok = await MediaPicker.saveFile(m.name.isEmpty ? 'file' : m.name, bytes);
        if (ok) messenger.showSnackBar(SnackBar(content: Text(tr('Файл сохранён'))));
      } on MediaError catch (e) {
        messenger.showSnackBar(SnackBar(content: Text(e.message)));
      } finally {
        bytes.fillRange(0, bytes.length, 0);
      }
    } finally {
      if (mounted) setState(() => _saving = false);
    }
  }
}

/// Перед отправкой файла: имя, размер, подпись и честное «что уйдёт вместе с ним».
/// Возвращает подпись (может быть пустой) или null — передумали.
Future<String?> confirmFile(BuildContext context, PickedFile f) async {
  final caption = TextEditingController();
  try {
    return await showModalBottomSheet<String>(
      context: context,
      isScrollControlled: true,
      backgroundColor: Stone.graphite2,
      showDragHandle: true,
      builder: (context) => Padding(
        padding: EdgeInsets.only(bottom: MediaQuery.of(context).viewInsets.bottom),
        child: SafeArea(
          child: Padding(
            padding: const EdgeInsets.fromLTRB(20, 0, 20, 16),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Row(
                  children: [
                    Container(
                      width: 48,
                      height: 48,
                      alignment: Alignment.center,
                      decoration: BoxDecoration(color: Stone.blue.withValues(alpha: .14), shape: BoxShape.circle),
                      child: const Icon(Icons.insert_drive_file_outlined, color: Stone.blue),
                    ),
                    const SizedBox(width: 12),
                    Expanded(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text(f.name, maxLines: 2, overflow: TextOverflow.ellipsis, style: const TextStyle(fontSize: 15.5)),
                          const SizedBox(height: 2),
                          Text(fileSize(f.data.length), style: const TextStyle(fontSize: 12.5, color: Stone.muted)),
                        ],
                      ),
                    ),
                  ],
                ),
                const SizedBox(height: 14),
                Row(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    const Icon(Icons.info_outline_rounded, size: 18, color: Stone.fire),
                    const SizedBox(width: 8),
                    Expanded(
                      child: Text(
                        tr('Файл уйдёт как есть, вместе со всем, что записано внутри: например, автором документа '
                            'или местом съёмки у фото. Фото без следов лучше отправлять как фото.'),
                        style: const TextStyle(fontSize: 13, color: Stone.muted, height: 1.4),
                      ),
                    ),
                  ],
                ),
                const SizedBox(height: 12),
                TextField(
                  controller: caption,
                  enableIMEPersonalizedLearning: false,
                  autofocus: Platform.isWindows,
                  minLines: 1,
                  maxLines: 4,
                  maxLength: 1000,
                  textCapitalization: TextCapitalization.sentences,
                  decoration: InputDecoration(hintText: tr('Подпись'), counterText: ''),
                  onSubmitted: (v) => Navigator.of(context).pop(v),
                ),
                const SizedBox(height: 12),
                FilledButton.icon(
                  icon: const Icon(Icons.arrow_upward_rounded),
                  label: Text(tr('Отправить')),
                  onPressed: () => Navigator.of(context).pop(caption.text),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  } finally {
    caption.dispose();
  }
}
