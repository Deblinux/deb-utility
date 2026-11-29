#!/usr/bin/env python3
"""Costruisce lang/strings.tsv da lang/strings.src.

L'ordine e il numero delle lingue non sono hardcoded: provengono da lang/langs.tsv
(codice<TAB>nome; prima riga = lingua originale delle chiavi). Ogni riga di
strings.src deve avere una colonna per lingua, separate da ' ::: '. Le colonne
finali possono mancare o essere vuote: vengono riempite con celle vuote e
src/i18n.rs mostra il testo originale UTF-8 per le chiavi non tradotte.

Il controllo finale segnala colonne errate, traduzioni mancanti e segnaposto
diversi: vengono confrontati tutti i token tra parentesi graffe ({}, {0},
{name}, ...), non solo il conteggio di '{}'.

Uso (da qualsiasi cartella):  python3 tools/extract_keys.py && python3 tools/build_strings.py
"""
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LANGS_FILE = ROOT / 'lang' / 'langs.tsv'
SRC_FILE = ROOT / 'lang' / 'strings.src'
KEYS_FILE = ROOT / 'lang' / 'keys.txt'
OUT_FILE = ROOT / 'lang' / 'strings.tsv'
SEP = ' ::: '


def read_langs():
    """Restituisce [(codice, nome)] nell'ordine delle colonne di strings.tsv."""
    langs = []
    for n, line in enumerate(LANGS_FILE.read_text(encoding='utf-8-sig').splitlines(), 1):
        if not line.strip() or line.lstrip().startswith('#'):
            continue
        parts = line.split('\t')
        if len(parts) < 2:
            raise SystemExit(f'{LANGS_FILE}:{n}: riga non valida (atteso codice<TAB>nome)')
        code, name = parts[0].strip(), parts[1].strip()
        if not code or not name:
            raise SystemExit(f'{LANGS_FILE}:{n}: codice o nome vuoto')
        if any(c.lower() == code.lower() for c, _ in langs):
            raise SystemExit(f'{LANGS_FILE}:{n}: codice duplicato {code!r}')
        langs.append((code, name))
    if len(langs) < 2:
        raise SystemExit(f'{LANGS_FILE}: servono almeno la lingua originale e una traduzione')
    return langs


def main():
    langs = read_langs()
    codes = [c for c, _ in langs]
    ncols = len(codes)

    keys = [k for k in KEYS_FILE.read_text(encoding='utf-8').split('\n') if k != '']
    src, badcols = {}, []
    for n, line in enumerate(SRC_FILE.read_text(encoding='utf-8-sig').split('\n'), 1):
        if not line.strip() or line.lstrip().startswith('#'):
            continue
        parts = [p.strip() for p in line.split(SEP)]
        if len(parts) > ncols:
            badcols.append((n, len(parts)))
            print(f'RIGA NON VALIDA ({n}): {len(parts)} colonne, lingua registrate {ncols}: {line[:80]}')
            continue
        # Una voce appena aggiunta puo' avere solo la chiave: le traduzioni
        # mancanti diventano celle vuote e ricadono sul testo originale.
        parts += [''] * (ncols - len(parts))
        src[parts[0]] = parts[1:]

    header = ', '.join(f'{c}={name}' for c, name in langs)
    out = [
        '# Generato da tools/build_strings.py: lang/strings.src + lang/langs.tsv.',
        f'# Colonne (ordine da lang/langs.tsv): {header}',
    ]
    missing, bad = [], []
    placeholder = re.compile(r'\{[^{}]*\}')
    for k in keys:
        t = src.get(k.strip())
        if not t:
            missing.append(k)
            continue
        lead = k[:len(k) - len(k.lstrip())]
        trail = k[len(k.rstrip()):]
        cols = [lead + x + trail for x in t]
        if len(cols) != ncols - 1:
            badcols.append((k, len(cols)))
        tokens = placeholder.findall(k)
        for code, c in zip(codes[1:], cols):
            if c and placeholder.findall(c) != tokens:
                bad.append((code, k))
        out.append('\t'.join([k] + cols))
    unused = [k for k in src if k not in {x.strip() for x in keys}]
    OUT_FILE.write_text('\n'.join(out) + '\n', encoding='utf-8')

    print(f'{len(out) - 2} voci scritte su {len(keys)} chiavi, {ncols - 1} lingue: {", ".join(codes[1:])}')
    print(f'COLONNE ERRATE: {len(badcols)}')
    print('SENZA TRADUZIONE:')
    for m in missing:
        print('  ', repr(m))
    print('SEGNAPOSTO DIVERSI:')
    for b in bad:
        print('  ', b)
    print('IN strings.src MA NON USATE:')
    for u in unused:
        print('  ', repr(u))


if __name__ == '__main__':
    main()
