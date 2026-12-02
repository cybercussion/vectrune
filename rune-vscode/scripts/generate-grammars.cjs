const { execFileSync } = require('node:child_process');
const path = require('node:path');

const python = process.env.PYTHON || (process.platform === 'win32' ? 'python' : 'python3');
execFileSync(python, [path.join(__dirname, 'generate_grammars.py')], { stdio: 'inherit' });
