"""Проверка английского перевода интерфейса (app/lib/en.dart).

    python tools/check-i18n.py            проверить; код выхода 1 — есть ошибки
    python tools/check-i18n.py --missing  напечатать заготовки недостающих строк

Что проверяется:
  * у каждой русской строки в app/lib есть перевод: и у обёрнутых в tr(), и у
    тех, что переводятся позже по значению (страны, NetHint, имя пути от движка);
  * подстановки {имя} в переводе те же, что в русском ключе, а у tr() в карте
    аргументов есть каждая подстановка ключа;
  * в русской строке без tr() нет интерполяции $ — её не перевести по ключу;
  * в словаре нет лишних строк и кириллицы в переводах.
Не проверяются: формы слов в plural(...) и строки с пометкой `// i18n: нет`.
"""
import os
import re
import sys

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', 'app', 'lib')
CYR = re.compile('[А-Яа-яЁё]')
PLACEHOLDER = re.compile(r'\{(\w+)\}')

# Ключи, которые приходят не из Dart, а от движка (Route::name и т. п.).
ENGINE_KEYS = {'Tor напрямую', 'напрямую, без Tor'}


# --- лексер строк Dart -------------------------------------------------------

def scan_string(s, i):
    raw = s[i] == 'r'
    if raw:
        i += 1
    q = s[i]
    end_q = q * 3 if s.startswith(q * 3, i) else q
    i += len(end_q)
    while i < len(s):
        if s.startswith(end_q, i):
            return i + len(end_q)
        c = s[i]
        if c == '\\' and not raw:
            i += 2
            continue
        if c == '\n' and len(end_q) == 1:
            return i
        if c == '$' and not raw and s.startswith('${', i):
            i = skip_braces(s, i + 1)
            continue
        i += 1
    return i


def skip_braces(s, i):
    depth = 0
    while i < len(s):
        c = s[i]
        if c == '{':
            depth += 1
        elif c == '}':
            depth -= 1
            if depth == 0:
                return i + 1
        elif c in '\'"':
            i = scan_string(s, i)
            continue
        i += 1
    return i


def literals(s):
    i, n = 0, len(s)
    while i < n:
        if s.startswith('//', i):
            j = s.find('\n', i)
            i = n if j < 0 else j
            continue
        if s.startswith('/*', i):
            j = s.find('*/', i)
            i = n if j < 0 else j + 2
            continue
        c = s[i]
        if c in '\'"' or (c == 'r' and i + 1 < n and s[i + 1] in '\'"' and not (s[i - 1].isalnum() or s[i - 1] == '_')):
            j = scan_string(s, i)
            yield i, j
            i = j
            continue
        i += 1


def groups(s):
    out = []
    for a, b in literals(s):
        if out and s[out[-1][-1][1]:a].strip() == '':
            out[-1].append((a, b))
        else:
            out.append([(a, b)])
    return out


ESC = {'n': '\n', 't': '\t', 'r': '\r', '\\': '\\', "'": "'", '"': '"', '$': '$', 'b': '\b', 'f': '\f', 'v': '\v'}


def value(lit):
    """Значение литерала (без интерполяции) или None, если в нём есть $."""
    raw = lit[0] == 'r'
    if raw:
        lit = lit[1:]
    ql = 3 if lit[:3] in ("'''", '"""') else 1
    body = lit[ql:-ql]
    if raw:
        return body
    out, i = [], 0
    while i < len(body):
        c = body[i]
        if c == '\\':
            d = body[i + 1]
            if d == 'u':
                if body[i + 2] == '{':
                    j = body.index('}', i)
                    out.append(chr(int(body[i + 3:j], 16)))
                    i = j + 1
                else:
                    out.append(chr(int(body[i + 2:i + 6], 16)))
                    i += 6
                continue
            out.append(ESC.get(d, d))
            i += 2
            continue
        if c == '$':
            return None
        out.append(c)
        i += 1
    return ''.join(out)


def group_value(s, g):
    parts = [value(s[a:b]) for a, b in g]
    return None if None in parts else ''.join(parts)


def line_of(s, pos):
    return s.count('\n', 0, pos) + 1


# --- сбор ключей ---------------------------------------------------------------

def collect(errors):
    """{ключ: [(файл, строка), ...]} всех русских строк интерфейса."""
    keys = {}
    for dp, _, fs in os.walk(ROOT):
        for f in sorted(fs):
            if not f.endswith('.dart') or f in ('en.dart', 'i18n.dart'):
                continue
            p = os.path.join(dp, f)
            rel = os.path.relpath(p, ROOT).replace('\\', '/')
            s = open(p, encoding='utf-8').read()
            for g in groups(s):
                a, b = g[0][0], g[-1][1]
                raw = s[a:b]
                if not CYR.search(raw):
                    continue
                ln = line_of(s, a)
                line_start = s.rfind('\n', 0, a) + 1
                line_end = s.find('\n', b)
                if '// i18n: нет' in s[line_start:line_end]:
                    continue
                stmt = s[max(s.rfind(';', 0, a), s.rfind('{\n', 0, a)) + 1:a]
                if re.search(r'\bplural\((?:(?!\bplural\().)*$', stmt, re.S) and not re.search(r'\btr\(\s*$', s[:a]):
                    continue
                key = group_value(s, g)
                where = f'{rel}:{ln}'
                if key is None:
                    errors.append(f'{where}: русская строка с $-интерполяцией — оберните в tr() с {{имя}}')
                    continue
                if re.search(r'\btr\(\s*$', s[:a]):
                    rest = s[b:]
                    m = re.match(r'\s*,\s*\{', rest)
                    names = set()
                    if m:
                        end = skip_braces(rest, m.end() - 1)
                        names = set(re.findall(r"'(\w+)'\s*:", rest[m.end() - 1:end]))
                    missing = set(PLACEHOLDER.findall(key)) - names
                    if missing:
                        errors.append(f'{where}: в tr() нет аргументов для {sorted(missing)}')
                keys.setdefault(key, []).append(where)
    for k in ENGINE_KEYS:
        keys.setdefault(k, []).append('движок')
    return keys


def dictionary(errors):
    """Пары (ключ, перевод) из en.dart по порядку."""
    p = os.path.join(ROOT, 'en.dart')
    s = open(p, encoding='utf-8').read()
    vals = []
    for g in groups(s):
        v = group_value(s, g)
        if v is None:
            errors.append(f'en.dart:{line_of(s, g[0][0])}: интерполяция в словаре')
            v = ''
        vals.append((v, line_of(s, g[0][0])))
    if len(vals) % 2:
        errors.append('en.dart: нечётное число строк — у какого-то ключа нет перевода')
    return [(vals[i][0], vals[i + 1][0], vals[i][1]) for i in range(0, len(vals) - 1, 2)]


def dart(s):
    return "'" + s.replace('\\', '\\\\').replace("'", "\\'").replace('\n', '\\n').replace('$', '\\$') + "'"


def main():
    errors = []
    keys = collect(errors)
    pairs = dictionary(errors)
    en = {}
    for k, v, ln in pairs:
        if k in en:
            errors.append(f'en.dart:{ln}: ключ повторяется: {k!r}')
        en[k] = v
        if k not in keys:
            errors.append(f'en.dart:{ln}: лишняя строка (в коде её нет): {k!r}')
        if CYR.search(v):
            errors.append(f'en.dart:{ln}: кириллица в переводе: {v!r}')
        if sorted(PLACEHOLDER.findall(k)) != sorted(PLACEHOLDER.findall(v)):
            errors.append(f'en.dart:{ln}: подстановки не совпадают: {k!r} -> {v!r}')
    missing = [k for k in keys if k not in en]
    if '--missing' in sys.argv:
        for k in missing:
            print(f'  {dart(k)}: {dart("")},  // {keys[k][0]}')
        return 0
    for k in missing:
        errors.append(f'{keys[k][0]}: нет перевода: {k!r}')
    for e in errors:
        print(e)
    print(f'строк: {len(keys)}, в словаре: {len(en)}, ошибок: {len(errors)}')
    return 1 if errors else 0


if __name__ == '__main__':
    sys.stdout.reconfigure(encoding='utf-8')
    sys.exit(main())
