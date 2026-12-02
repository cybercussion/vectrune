const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const path = require('node:path');
const { before, test } = require('node:test');
const oniguruma = require('vscode-oniguruma');
const textmate = require('vscode-textmate');
const manifest = require('../package.json');

const extensionRoot = path.resolve(__dirname, '..');
const grammars = new Map();

before(async () => {
    const paths = new Map(manifest.contributes.grammars.map(contribution =>
        [contribution.scopeName, path.resolve(extensionRoot, contribution.path)]
    ));
    const wasm = await fs.readFile(require.resolve('vscode-oniguruma/release/onig.wasm'));
    await oniguruma.loadWASM(wasm);
    const registry = new textmate.Registry({
        onigLib: Promise.resolve({
            createOnigScanner: patterns => new oniguruma.OnigScanner(patterns),
            createOnigString: text => new oniguruma.OnigString(text),
        }),
        loadGrammar: async scope => {
            const grammarPath = paths.get(scope);
            if (!grammarPath) return null;
            assert.ok(grammarPath.startsWith(extensionRoot + path.sep));
            return textmate.parseRawGrammar(await fs.readFile(grammarPath, 'utf8'), grammarPath);
        },
    });
    for (const scope of paths.keys()) {
        const grammar = await registry.loadGrammar(scope);
        assert.ok(grammar);
        grammars.set(scope, grammar);
    }
});

function assertScope(line, value, scope, language = 'rune') {
    const tokens = grammars.get('source.' + language).tokenizeLine(line).tokens;
    assert.ok(tokens.some(token =>
        line.slice(token.startIndex, token.endIndex) === value && token.scopes.includes(scope)
    ), `Expected ${JSON.stringify(value)} to have scope ${scope} in ${line}`);
}

test('highlights Rune headers, imports, assignments and interpolation', () => {
    assertScope('@Route/GET /items/{id}', '/GET /items/{id}', 'string.unquoted.section.path.rune');
    assertScope('@Schema/User', 'Schema', 'entity.name.type.section.rune');
    assertScope('@Schema/User', '/User', 'string.unquoted.section.path.rune');
    assertScope('import "app.rune"', 'import', 'keyword.control.import.rune');
    assertScope('name= "Item {obj.id}"', 'name', 'variable.other.property.rune');
    assertScope('name= "Item {obj.id}"', '{obj.id}', 'variable.other.interpolated.rune');
    assertScope('    assert res.status == 200', 'assert', 'keyword.control.rune');
    assertScope('    assert res.status == 200', '200', 'constant.numeric.rune');
});

test('highlights comment lines without swallowing references and CSS colors', () => {
    assertScope('  # note', '  # note', 'comment.line.number-sign.rune');
    for (const line of ['    validate body #User', '    color: #ffffff']) {
        assert.ok(grammars.get('source.rune').tokenizeLine(line).tokens.every(token =>
            !token.scopes.includes('comment.line.number-sign.rune')
        ));
    }
});

test('highlights Rune placeholders, collections and reference words', () => {
    assertScope('path = "%ROOT%"', '%ROOT%', 'constant.other.placeholder.rune');
    assertScope('secret = $jwt_secret$', '$jwt_secret$', 'variable.other.environment.rune');
    assertScope('token_credentials {', 'token_credentials', 'variable.other.property.rune');
    assertScope('data = [{"x": 1}]', '[', 'punctuation.section.brackets.begin.rune');
    assertScope('data = [{"x": 1}]', '{', 'punctuation.section.braces.begin.rune');
    assertScope('data = [{"x": 1}]', '}', 'punctuation.section.braces.end.rune');
    assertScope('data = [{"x": 1}]', ']', 'punctuation.section.brackets.end.rune');
    assertScope('    run:', 'run', 'keyword.other.block.rune');
    assertScope('action tick():', 'action', 'keyword.declaration.action.rune');
    assertScope('return skaters as xml', 'as', 'keyword.control.rune');
    assertScope('    skaters = load-rune skateboarders.rune', 'load-rune', 'support.function.builtin.rune');
    assertScope('    set-memory skaters skaters', 'set-memory', 'support.function.builtin.rune');
    assertScope('    start-timer 500 then tick', 'start-timer', 'support.function.builtin.rune');
    assertScope('    n = floor(2)', 'floor', 'support.function.builtin.rune');
    assert.ok(grammars.get('source.rune').tokenizeLine('    x = made-up.load-rune foo').tokens
        .every(token => !token.scopes.includes('support.function.builtin.rune')));
});

test('recognizes Vect scripts, their operators and their reference words', async () => {
    const vect = manifest.contributes.languages.find(language => language.id === 'vect');
    assert.deepEqual(vect.extensions, ['.vect']);
    const config = JSON.parse(await fs.readFile(path.resolve(extensionRoot, vect.configuration), 'utf8'));
    assert.equal(config.comments.lineComment, '#');
    const indents = new RegExp(config.indentationRules.increaseIndentPattern);
    assert.ok(indents.test('while attempts > 0: # remaining attempts'));
    assert.ok(indents.test('    "box", "ramp":'));
    assert.ok(!indents.test('    # example:'));
    assert.ok(!indents.test('    stdio -> "prompt:"'));
    assertScope('#!VECT', '#!VECT', 'comment.line.shebang.vect', 'vect');
    assertScope('name <- stdio', '<-', 'keyword.operator.vect', 'vect');
    assertScope('set attempts = 2', 'attempts', 'variable.other.assignment.vect', 'vect');
    assertScope('while attempts > 0:', 'while', 'keyword.control.vect', 'vect');
    assertScope('    stdio -> "Hi #{name}!" # note', '->', 'keyword.operator.vect', 'vect');
    assertScope('    stdio -> "Hi #{name}!" # note', '{name}', 'variable.other.interpolated.rune', 'vect');
    assertScope('    stdio -> "Hi #{name}!" # note', '# note', 'comment.line.number-sign.vect', 'vect');
    assertScope('    .. "More"', '..', 'keyword.operator.vect', 'vect');
    assertScope('    parse-json body as parsed', 'parse-json', 'support.function.builtin.vect', 'vect');
    assertScope('record = db.request("local.rune", "main", packet)', 'db.request', 'support.function.builtin.vect', 'vect');
    assertScope('label = "abc"', 'abc', 'string.quoted.double.vect', 'vect');
});

test('indents Rune blocks and preserves indentation on blank lines', async () => {
    const language = manifest.contributes.languages[0];
    assert.ok(language.extensions.includes('.rune'));
    const config = JSON.parse(await fs.readFile(path.resolve(extensionRoot, language.configuration), 'utf8'));
    assert.equal(config.comments.lineComment, '#');
    const opensBlock = new RegExp(config.indentationRules.increaseIndentPattern);
    for (const line of ['run:', 'view:', '  if res.status == 200:', '    action play(index):  ', 'values:']) {
        assert.ok(opensBlock.test(line), line);
    }
    for (const line of ['    ', '  # example:', '  name = "x:"', '@Route/GET/items']) {
        assert.ok(!opensBlock.test(line), line);
    }
    assert.equal(config.indentationRules.decreaseIndentPattern, undefined);
});
