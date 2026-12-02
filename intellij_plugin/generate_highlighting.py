"""Build IntelliJ word lists from the public Vectrune reference."""
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'teaching_website'))
from reference_inventory import editor_vocabulary


def generate(output):
    rows = [f'{language}.{kind}={word}'
            for language, kinds in editor_vocabulary().items()
            for kind, words in kinds.items()
            for word in words]
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text('\n'.join(rows) + '\n', encoding='utf-8', newline='\n')


if __name__ == '__main__':
    generate(Path(sys.argv[1]))
