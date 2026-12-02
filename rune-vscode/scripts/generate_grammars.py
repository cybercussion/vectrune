"""Fill the VS Code TextMate grammars with the shared editor vocabulary."""
from pathlib import Path
import json
import plistlib
import re
import sys

EXTENSION = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(EXTENSION.parent / 'teaching_website'))
from reference_inventory import editor_vocabulary


def alternation(words):
    return '|'.join(re.escape(word) for word in sorted(words, key=lambda word: (-len(word), word)))


def generate():
    with (EXTENSION / 'syntaxes/rune.tmLanguage').open('rb') as source:
        rune = plistlib.load(source)
    vect = json.loads((EXTENSION / 'syntaxes/vect.tmLanguage.json').read_text(encoding='utf-8'))

    output = EXTENSION / 'generated'
    output.mkdir(exist_ok=True)
    for language, words in editor_vocabulary().items():
        grammar = rune if language == 'rune' else vect
        rules = grammar['repository']
        keyword = alternation(words['keyword'])
        rules['keyword'] = {
            'name': f'keyword.control.{language}',
            'match': rf'(?<![\w.-])(?:{keyword})(?![\w.-])',
        }
        builtin = alternation(words['builtin'])
        name = rf'(?<![\w.-])(?:{builtin})(?![\w.-])'
        rules['builtin'] = {
            'name': f'support.function.builtin.{language}',
            'match': rf'(?:^[ \t]*|(?<==)[ \t]*)\K{name}|{name}(?=[ \t]*\()',
        }
        if language == 'rune':
            rules['block-keyword'] = {
                'match': rf'^[ \t]*({keyword})[ \t]*:[ \t]*$',
                'captures': {'1': {'name': 'keyword.other.block.rune'}},
            }

        path = output / f'{language}.tmLanguage.json'
        path.write_text(json.dumps(grammar, indent=2, ensure_ascii=False) + '\n',
                        encoding='utf-8', newline='\n')


if __name__ == '__main__':
    generate()
