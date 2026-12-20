import 'dart:typed_data';

import 'package:flutter/foundation.dart'
    show TargetPlatform, defaultTargetPlatform;
import 'package:flutter/services.dart'
    show MethodChannel, PlatformException, MissingPluginException;
import 'package:material_ui/material_ui.dart';

/// A sender's round badge: their initials on a colour picked from their
/// name, the same colour every time, so a sender is recognised at a glance.
class SenderAvatar extends StatelessWidget {
  const SenderAvatar({
    super.key,
    required this.name,
    this.size = 40,
    this.email,
  });

  final String name;
  final String? email;
  final double size;

  /// Muted tones that keep white initials readable, in light and dark.
  static const _palette = [
    Color(0xFF0C7F7D),
    Color(0xFF3B5BA9),
    Color(0xFF8A4FB2),
    Color(0xFFB5487A),
    Color(0xFFC0573A),
    Color(0xFFA77B12),
    Color(0xFF4E7D33),
    Color(0xFF55667A),
  ];

  /// Up to two letters: the first of the first and last words.
  static String initials(String name) {
    final words = name
        .replaceAll(RegExp(r'[<>"@].*$'), '')
        .split(RegExp(r'\s+'))
        .where((word) => word.isNotEmpty)
        .toList();
    if (words.isEmpty) {
      return name.isEmpty ? '?' : name.characters.first.toUpperCase();
    }
    final first = words.first.characters.first;
    final last = words.length > 1 ? words.last.characters.first : '';
    return '$first$last'.toUpperCase();
  }

  @override
  Widget build(BuildContext context) {
    final hash = name.codeUnits.fold<int>(
      0,
      (value, unit) => (value * 31 + unit) & 0x7fffffff,
    );
    final badge = Container(
      width: size,
      height: size,
      alignment: Alignment.center,
      decoration: BoxDecoration(
        color: _palette[hash % _palette.length],
        shape: BoxShape.circle,
      ),
      child: Text(
        initials(name),
        style: TextStyle(
          color: Colors.white,
          fontSize: size * 0.38,
          fontWeight: FontWeight.w600,
          letterSpacing: 0.2,
        ),
      ),
    );
    final address = email;
    if (address == null ||
        address.isEmpty ||
        defaultTargetPlatform != TargetPlatform.iOS) {
      return badge;
    }
    return _ContactPhoto(
      key: ValueKey(address),
      address: address,
      size: size,
      badge: badge,
    );
  }
}

class _ContactPhoto extends StatefulWidget {
  const _ContactPhoto({
    super.key,
    required this.address,
    required this.size,
    required this.badge,
  });
  final String address;
  final double size;
  final Widget badge;
  @override
  State<_ContactPhoto> createState() => _ContactPhotoState();
}

class _ContactPhotoState extends State<_ContactPhoto> {
  late final Future<Uint8List?> _thumbnail = _load();

  Future<Uint8List?> _load() async {
    try {
      return await const MethodChannel('courly/contacts')
          .invokeMethod<Uint8List>('thumbnail', widget.address);
    } on PlatformException {
      return null;
    } on MissingPluginException {
      return null;
    }
  }

  @override
  Widget build(BuildContext context) => FutureBuilder<Uint8List?>(
    future: _thumbnail,
    builder: (context, snapshot) {
      final bytes = snapshot.data;
      if (bytes == null) return widget.badge;
      return ClipOval(
        child: Image.memory(
          bytes,
          width: widget.size,
          height: widget.size,
          fit: BoxFit.cover,
          errorBuilder: (context, error, stack) => widget.badge,
        ),
      );
    },
  );
}
