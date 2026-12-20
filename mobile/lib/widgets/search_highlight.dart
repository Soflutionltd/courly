import 'dart:convert';

import 'package:flutter/widgets.dart';

final _queryParts = RegExp(
  r'(?:^|\s)(?:(from|with|to|has|is|before|after|label|account|folder|in|type):("[^"]*"|\S+)|(\S+))',
  caseSensitive: false,
);

List<String> searchTerms(String query) {
  final terms = <String>{};
  for (final part in _queryParts.allMatches(query)) {
    final operator = part[1]?.toLowerCase();
    if (operator != null && operator != 'from' && operator != 'with') continue;
    final word = (part[2] ?? part[3]!).replaceAll(RegExp(r'^"+|"+$'), '');
    if (word.runes.length >= 2) terms.add(word);
  }
  return terms.toList()
    ..sort((a, b) => b.runes.length.compareTo(a.runes.length));
}

final _words = RegExp(r'[\p{Alphabetic}\p{N}]+', unicode: true);

int? _prefixEnd(String text, int start, String term) {
  final cursor = RuneIterator.at(text, start);
  for (final wanted in term.runes) {
    if (!cursor.moveNext() ||
        String.fromCharCode(cursor.current).toLowerCase() !=
            String.fromCharCode(wanted).toLowerCase()) {
      return null;
    }
  }
  return cursor.rawIndex + cursor.currentSize;
}

class SearchHighlight extends StatelessWidget {
  const SearchHighlight(
    this.text, {
    super.key,
    required this.terms,
    this.style,
    this.maxLines,
    this.overflow,
  });

  final String text;
  final List<String> terms;
  final TextStyle? style;
  final int? maxLines;
  final TextOverflow? overflow;

  @override
  Widget build(BuildContext context) {
    final spans = <TextSpan>[];
    var offset = 0;
    if (terms.isNotEmpty) {
      for (final word in _words.allMatches(text)) {
        if (word.start < offset) continue;
        for (final term in terms) {
          final end = _prefixEnd(text, word.start, term);
          if (end == null) continue;
          if (offset < word.start) {
            spans.add(TextSpan(text: text.substring(offset, word.start)));
          }
          spans.add(
            TextSpan(
              text: text.substring(word.start, end),
              style: const TextStyle(
                backgroundColor: Color(0xffffe04d),
                color: Color(0xff1f1f1f),
              ),
            ),
          );
          offset = end;
          break;
        }
      }
    }
    if (spans.isEmpty) {
      return Text(text, style: style, maxLines: maxLines, overflow: overflow);
    }
    if (offset < text.length) spans.add(TextSpan(text: text.substring(offset)));
    return Text.rich(
      TextSpan(children: spans),
      style: style,
      maxLines: maxLines,
      overflow: overflow,
    );
  }
}

/// Only numeric code points cross into the script. Mail stays in text nodes.
String highlightMailScript(List<String> terms) {
  final points = jsonEncode(terms.map((term) => term.runes.toList()).toList());
  return '''
(() => {
  const terms = $points.map(term => term.map(n => String.fromCodePoint(n).toLowerCase()));
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  const nodes = [];
  while (walker.nextNode()) {
    const node = walker.currentNode;
    if (!node.parentElement.closest('script,style,noscript,textarea,select,svg')) nodes.push(node);
  }
  for (const node of nodes) {
    const text = node.data;
    let offset = 0;
    const fragment = document.createDocumentFragment();
    for (const word of text.matchAll(/[\\p{Alphabetic}\\p{N}]+/gu)) {
      if (word.index < offset) continue;
      for (const term of terms) {
        let end = word.index;
        const matches = term.every(wanted => {
          if (end >= text.length) return false;
          const found = String.fromCodePoint(text.codePointAt(end));
          end += found.length;
          return found.toLowerCase() === wanted;
        });
        if (!matches) continue;
        const mark = document.createElement('mark');
        mark.style.cssText = 'background:#ffe04d!important;color:#1f1f1f!important';
        mark.textContent = text.slice(word.index, end);
        fragment.append(text.slice(offset, word.index), mark);
        offset = end;
        break;
      }
    }
    if (offset) {
      fragment.append(text.slice(offset));
      node.replaceWith(fragment);
    }
  }
})()
''';
}
