#!/usr/bin/env python3
"""Estrae dai sorgenti tutte le stringhe traducibili (chiavi italiane) e le scrive in lang/keys.txt.

I percorsi sono relativi alla radice del progetto, individuata dalla posizione dello
script: così il tool funziona da qualsiasi cartella. Le chiavi che non compaiono come
letterali nei pattern qui sotto stanno in lang/extra_keys.txt (unici punti di
manutenzione), mentre l'elenco delle lingue non interessa questo script: è in
lang/langs.tsv ed è letto da tools/build_strings.py e src/i18n.rs.
"""
import re, glob
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

LIT = r'"((?:[^"\\]|\\.)*)"'


def unesc(s):
    return s.replace('\\"', '"').replace("\\'", "'").replace('\\\\', '\\')


def read(rel):
    return (ROOT / rel).read_text(encoding='utf-8')


keys = []


def add(k):
    k = unesc(k)
    # `("services".into(), ...)` in pages_services.rs è un tag della coda
    # operazioni, non un'etichetta visibile: non deve diventare una chiave i18n.
    if k == 'services':
        return
    if k and k not in keys and re.search(r'[A-Za-zÀ-ÿ]{2,}|^n/d$', k):
        keys.append(k)


files = sorted(glob.glob(str(ROOT / 'src' / '*.rs')))
for fn in files:
    if fn.endswith('i18n.rs'):
        continue
    s = Path(fn).read_text(encoding='utf-8')
    for m in re.finditer(r'\btr?\(\s*' + LIT + r'\s*,?\s*\)', s):
        add(m.group(1))
    for m in re.finditer(r'\btf\(\s*' + LIT, s):
        add(m.group(1))
    for m in re.finditer(r'ui::hint\(\s*ui,\s*' + LIT, s):
        add(m.group(1))
    for m in re.finditer(r'ui::title\(ui, ' + LIT, s):
        add(m.group(1))
    for helper in ('title_compact', 'title_balanced'):
        for m in re.finditer(r'ui::' + helper + r'\(\s*ui\s*,\s*' + LIT, s):
            add(m.group(1))
    for m in re.finditer(r'ui::section(?:_compact)?\(\s*ui\s*,\s*' + LIT + r'\s*,\s*' + LIT + r'\s*,\s*' + LIT, s):
        add(m.group(2)); add(m.group(3))
    for m in re.finditer(r'ui::kpi_card(?:_compact)?\(\s*ui\s*,\s*' + LIT + r'\s*,\s*[^,]+,\s*' + LIT, s):
        add(m.group(2))
    # Il campo di stato può avere qualsiasi nome (per esempio
    # `self.restore_history_kind` nella cronologia unificata).
    for m in re.finditer(r'sub_tabs\(\s*ui,\s*&mut self\.\w+,\s*&\[(.*?)\]\s*,?\s*\)', s, re.S):
        for l in re.finditer(LIT, m.group(1)):
            add(l.group(1))
    for m in re.finditer(r'ui::gauge\(\s*ui,\s*[^,]+,\s*' + LIT, s):
        add(m.group(1))
    for m in re.finditer(r'ui::kv\(\s*ui,\s*' + LIT, s):
        add(m.group(1))
    for m in re.finditer(r'\(Page::\w+,\s*' + LIT + r',\s*' + LIT + r'\)', s):
        add(m.group(1)); add(m.group(2))
    for m in re.finditer(r'\(Page::\w+,\s*' + LIT + r'\)', s):
        add(m.group(1))
    for m in re.finditer(r'\(\s*' + LIT + r'\.into\(\),', s):
        add(m.group(1))
    # `Err("...".into())` sono messaggi d'errore interni, non etichette visibili.
    for m in re.finditer(r'(?<!Err)\(\s*' + LIT + r'\.into\(\)', s):
        add(m.group(1))

s = read('src/main.rs')
for m in re.finditer(r'^\s*\(\s*"([A-ZÀ-Ú ]+)",', s, re.M):
    add(m.group(1))
s = read('src/cleaner.rs')
for m in re.finditer(r'mk\(Kind::\w+,\s*' + LIT + r',\s*' + LIT, s):
    add(m.group(1)); add(m.group(2))
s = read('src/health.rs')
for m in re.finditer(r'mk\(\s*' + LIT + r',\s*Status::\w+,\s*' + LIT, s):
    add(m.group(1)); add(m.group(2))
for m in re.finditer(r'mk\(\s*' + LIT + r',', s):
    add(m.group(1))
s = read('src/pages_admin.rs')
for m in re.finditer(r'push_prop\(\s*&mut props,\s*' + LIT + r',\s*' + LIT, s):
    add(m.group(2))
s = read('src/info.rs')
for m in re.finditer(r'\(\s*' + LIT + r',\s*"(?:sys_vendor|product_name|board_name|bios_vendor|bios_version|bios_date)"\)', s):
    add(m.group(1))
s = read('src/pages_sys.rs')
a = s.index('fn describe_disk'); b = s.index('fn disk_label')
for m in re.finditer(LIT, s[a:b]):
    if ' ' in m.group(1) or m.group(1).startswith(('SSD', 'HDD', 'Disco', 'Tipo', 'Scheda')):
        add(m.group(1))
s = read('src/pages_clean.rs')
for blk in re.finditer(r'const SERVICES.*?\];', s, re.S):
    for l in re.finditer(LIT, blk.group(0)):
        add(l.group(1))
for blk in re.finditer(r'let profiles.*?\n        \];', s, re.S):
    for l in re.finditer(LIT, blk.group(0)):
        if ' ' in l.group(1) and 'sh' not in l.group(1)[:2] and 'if [' not in l.group(1) and 'powerprofilesctl' not in l.group(1):
            add(l.group(1))
for l in re.finditer(r'\(\s*' + LIT + r',\s*format!\(', s):
    add(l.group(1))

# Chiavi visibili che non sono intercettate dai pattern generici (es. stati calcolati).
for line in read('lang/extra_keys.txt').split('\n'):
    if line and not line.lstrip().startswith('#'):
        add(line)

s = read('src/timers_state.rs')
# Etichette traducibili delle categorie e delle frequenze del Pianificatore.
for m in re.finditer(r'\(\s*"[^"]+"\s*,\s*"((?:[^"\\]|\\.)*)"\s*,\s*(?:true|false)\s*\)', s):
    add(m.group(1))
for m in re.finditer(r'\(\s*"[^"]+"\s*,\s*"((?:[^"\\]|\\.)*)"\s*\)', s):
    add(m.group(1))

s = read('src/pages_guide.rs')
a = s.index('// GUIDE-BEGIN'); b = s.index('// GUIDE-END')
for m in re.finditer(LIT, s[a:b]):
    add(m.group(1))
s = read('src/solutions.rs')
if '// SOLUTIONS-BEGIN' in s and '// SOLUTIONS-END' in s:
    a = s.index('// SOLUTIONS-BEGIN'); b = s.index('// SOLUTIONS-END')
    for m in re.finditer(LIT, s[a:b]):
        add(m.group(1))

(ROOT / 'lang' / 'keys.txt').write_text('\n'.join(keys) + '\n', encoding='utf-8')
print(len(keys), 'chiavi')
