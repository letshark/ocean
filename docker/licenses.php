<?php

declare(strict_types=1);

/**
 * Checks the licences of every crate a package depends on (normal and
 * build dependencies, transitively), from `cargo metadata` output:
 *
 *   cargo metadata --locked --format-version 1 >metadata.json
 *   php licenses.php metadata.json PACKAGE
 *
 * Ocean's core is MIT (ADR-0012), and `sea` embeds these crates (the policy
 * decided with spike S5, ADR-0008). Two groups:
 * - shipped: reached through normal dependencies without passing through a
 *   proc-macro crate, so linked into the binary. Each SPDX expression must
 *   be satisfiable with permissive licences only.
 * - build-time only: build dependencies and everything a proc-macro crate
 *   pulls in. They run on the build machine and are not in the binary, so
 *   MPL-2.0 (file-level copyleft, which binds only modified MPL files) is
 *   accepted there too.
 * `OR` needs one allowed side, `AND` needs both, `WITH` exceptions are
 * accepted on an allowed licence. A crate without an SPDX expression fails.
 * Prints the licences in use per group and exits 1 if any crate does not
 * pass.
 */

const ALLOWED = [
    '0BSD', 'Apache-2.0', 'BSD-2-Clause', 'BSD-3-Clause', 'BSL-1.0', 'CC0-1.0', 'ISC',
    'MIT', 'MIT-0', 'Unicode-3.0', 'Unicode-DFS-2016', 'Unlicense', 'Zlib',
];
const ALLOWED_BUILD_TIME = [...ALLOWED, 'MPL-2.0'];

/**
 * Whether an SPDX expression can be satisfied with the allowed licences.
 *
 * @param list<string> $tokens
 * @param list<string> $allowed
 */
function satisfiable(array &$tokens, array $allowed): bool
{
    $result = term($tokens, $allowed);
    while (($tokens[0] ?? null) === 'OR') {
        array_shift($tokens);
        $result = term($tokens, $allowed) || $result;
    }

    return $result;
}

/**
 * @param list<string> $tokens
 * @param list<string> $allowed
 */
function term(array &$tokens, array $allowed): bool
{
    $result = factor($tokens, $allowed);
    while (($tokens[0] ?? null) === 'AND') {
        array_shift($tokens);
        $result = factor($tokens, $allowed) && $result;
    }

    return $result;
}

/**
 * @param list<string> $tokens
 * @param list<string> $allowed
 */
function factor(array &$tokens, array $allowed): bool
{
    $token = array_shift($tokens) ?? throw new UnexpectedValueException('unexpected end of expression');
    if ($token === '(') {
        $result = satisfiable($tokens, $allowed);
        if (array_shift($tokens) !== ')') {
            throw new UnexpectedValueException('missing )');
        }
    } else {
        $result = in_array(rtrim($token, '+'), $allowed, true);
    }
    if (($tokens[0] ?? null) === 'WITH') {
        array_shift($tokens);
        array_shift($tokens);
    }

    return $result;
}

/**
 * @param list<string> $allowed
 */
function allowedExpression(string $expression, array $allowed): bool
{
    // Older crates write "MIT/Apache-2.0" for "MIT OR Apache-2.0".
    $normalised = str_replace('/', ' OR ', $expression);
    $tokens = preg_split('/\s+|(?=[()])|(?<=[()])/', trim($normalised), flags: PREG_SPLIT_NO_EMPTY) ?: [];
    $result = satisfiable($tokens, $allowed);
    if ($tokens !== []) {
        throw new UnexpectedValueException('trailing tokens: ' . implode(' ', $tokens));
    }

    return $result;
}

if (!isset($argv[1], $argv[2])) {
    fwrite(STDERR, "usage: php licenses.php METADATA.json PACKAGE\n");
    exit(2);
}
$metadata = json_decode((string) file_get_contents($argv[1]), true, flags: JSON_THROW_ON_ERROR);
$root = $argv[2];

$packages = [];
foreach ($metadata['packages'] as $package) {
    $packages[$package['id']] = $package;
}
$nodes = [];
foreach ($metadata['resolve']['nodes'] as $node) {
    $nodes[$node['id']] = $node;
}
$rootId = array_key_first(array_filter($packages, static fn(array $package): bool => $package['name'] === $root))
    ?? throw new RuntimeException("package {$root} not found");

$isProcMacro = static fn(string $id): bool => array_filter(
    $packages[$id]['targets'],
    static fn(array $target): bool => in_array('proc-macro', $target['kind'], true),
) !== [];

/**
 * Packages reachable from $start through edges of the given kinds; with
 * $throughProcMacros false, a proc-macro crate is not entered.
 *
 * @param list<string|null> $kinds dependency kinds (null: normal)
 *
 * @return array<string, true>
 */
$reachable = static function (string $start, array $kinds, bool $throughProcMacros) use ($nodes, $isProcMacro): array {
    $seen = [$start => true];
    $queue = [$start];
    while ($queue !== []) {
        foreach ($nodes[array_shift($queue)]['deps'] ?? [] as $dependency) {
            $matches = array_filter($dependency['dep_kinds'], static fn(array $kind): bool => in_array($kind['kind'], $kinds, true));
            $id = $dependency['pkg'];
            if ($matches === [] || isset($seen[$id]) || (!$throughProcMacros && $isProcMacro($id))) {
                continue;
            }
            $seen[$id] = true;
            $queue[] = $id;
        }
    }
    unset($seen[$start]);

    return $seen;
};

// Dev dependencies are not part of what ships or builds the binary.
$shipped = $reachable($rootId, [null], false);
$buildTime = array_diff_key($reachable($rootId, [null, 'build'], true), $shipped);

$failures = [];
foreach (['shipped' => [$shipped, ALLOWED], 'build-time only' => [$buildTime, ALLOWED_BUILD_TIME]] as $group => [$ids, $allowed]) {
    $byLicence = [];
    foreach (array_keys($ids) as $id) {
        $package = $packages[$id];
        $label = "{$package['name']} {$package['version']} ({$group})";
        $licence = $package['license'] ?? null;
        if ($licence === null) {
            $failures[] = "{$label}: no SPDX licence expression" . (isset($package['license_file']) ? " (licence file: {$package['license_file']})" : '');
            continue;
        }
        try {
            if (!allowedExpression($licence, $allowed)) {
                $failures[] = "{$label}: {$licence}";
            }
        } catch (UnexpectedValueException $error) {
            $failures[] = "{$label}: cannot read \"{$licence}\": {$error->getMessage()}";
        }
        $byLicence[$licence][] = $package['name'];
    }
    ksort($byLicence);
    printf("%s, %s: %d crates\n", $root, $group, count($ids));
    foreach ($byLicence as $licence => $names) {
        printf("  %4d  %s%s\n", count($names), $licence, count($names) <= 2 ? ' (' . implode(', ', $names) . ')' : '');
    }
}
foreach ($failures as $failure) {
    echo "FAIL  {$failure}\n";
}
exit($failures === [] ? 0 : 1);
