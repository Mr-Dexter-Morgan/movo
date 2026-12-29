#!/usr/bin/env python3
"""Checks both Russian translation catalogues against their shipped English counterparts."""
from pathlib import Path
import ast, re, sys
ROOT = Path(__file__).resolve().parents[1]

def entries(path):
    result = {}
    for block in path.read_text(encoding='utf-8').split('\n\n'):
        ctx, key, value, field = '', '', '', None
        for line in block.splitlines():
            line = line.strip()
            if line.startswith(('msgctxt ', 'msgid ', 'msgstr ')):
                field, q = line.split(' ', 1)
                a = ast.literal_eval(q)
            elif line.startswith('"') and field:
                a = ast.literal_eval(line)
            else:
                continue
            if field == 'msgctxt': ctx += a
            elif field == 'msgid': key += a
            elif field == 'msgstr': value += a
        if key: result[(ctx, key)] = value
    return result

def main():
    errors=[]
    checks = {
        'crates/texts/src/lib.rs': ['Lang::Ru', '"ru" => Lang::Ru', '0x19', 'Lang::Ru => "ru"'],
        'crates/app/src/settings.rs': ['"auto", "uk", "en", "ru"', 'texts::Lang::Ru => "ru"'],
        'crates/settings-window/ui/settings.slint': ['"Українська", "English", "Русский"'],
        'crates/changelog/build.rs': ['root.join("ru")'],
        'crates/changelog/src/lib.rs': ['Lang::Ru', 'RU_MONTHS'],
    }
    for file, terms in checks.items():
        source = (ROOT/file).read_text(encoding='utf-8')
        for term in terms:
            if term not in source: errors.append(f'{file}: missing Russian wiring: {term}')
    for name in ['settings-window.po', 'texts.po']:
        en = entries(ROOT/'translations/en/LC_MESSAGES'/name)
        path = ROOT/'translations/ru/LC_MESSAGES'/name
        if not path.exists():
            errors.append(f'{name}: Russian catalogue missing')
            continue
        ru = entries(path)
        if set(en) != set(ru): errors.append(f'{name}: translation key mismatch')
        for key, text in ru.items():
            if not text.strip(): errors.append(f'{name}: empty translation for {key}')
            if key[1].count('{}') != text.count('{}'): errors.append(f'{name}: placeholder count mismatch: {key}')
        print(f'{name}: {len(ru)} translated keys of {len(en)}')
    if errors:
        print('\n'.join(errors)); return 1
    print('RU catalogue parity PASS');return 0
if __name__=='__main__': sys.exit(main())
