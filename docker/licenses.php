<?php

declare(strict_types=1);

/**
 * Checks the licences of every crate the given packages depend on (normal
 * and build dependencies, transitively), from `cargo metadata` output:
 *
 *   cargo metadata --locked --format-version 1 >metadata.json
 *   php licenses.php metadata.json PACKAGE...
 *
 * Ocean's core is MIT (ADR-0012), and its binaries embed these crates
 * (the policy of ADR-0008). Two groups per package:
 * - shipped: reached through normal dependencies without passing through a
 *   proc-macro crate, so linked into the binary. Each SPDX expression must
 *   be satisfiable with permissive licences only.
 * - build-time only: build dependencies and everything a proc-macro crate
 *   pulls in. They run on the build machine and are not in the binary, so
 *   MPL-2.0 (file-level copyleft, which binds only modified MPL files) is
 *   accepted there too, and two permissive licences outside the shipped
 *   list: CDLA-Permissive-2.0 (data, such as a CA list) and bzip2-1.0.6
 *   (BSD-style), which ext-php-rs's Windows build pulls in (ADR-0008).
 * `OR` needs one allowed side, `AND` needs both, `WITH` takes an exception
 * on an allowed licence. Operators and licence identifiers are compared
 * without case, as SPDX does. A crate without an SPDX expression fails.
 * Every platform's crates are counted, not only the build host's: a crate
 * that only another platform links still has to pass.
 * Prints the licences in use per package and group, and exits 1 if any
 * crate does not pass, 2 on a wrong argument.
 */

const ALLOWED = [
    '0BSD', 'Apache-2.0', 'BSD-2-Clause', 'BSD-3-Clause', 'BSL-1.0', 'CC0-1.0', 'ISC',
    'MIT', 'MIT-0', 'Unicode-3.0', 'Unicode-DFS-2016', 'Unlicense', 'Zlib',
];
const ALLOWED_BUILD_TIME = [...ALLOWED, 'MPL-2.0', 'CDLA-Permissive-2.0', 'bzip2-1.0.6'];

/**
 * The operator `$token` is (AND, OR, WITH), whatever its case, or null.
 */
function operator(?string $token): ?string
{
    $upper = strtoupper($token ?? '');

    return in_array($upper, ['AND', 'OR', 'WITH'], true) ? $upper : null;
}

/**
 * Whether an SPDX expression can be satisfied with the allowed licences.
 *
 * @param list<string> $tokens
 * @param list<string> $allowed lowercase
 */
function satisfiable(array &$tokens, array $allowed): bool
{
    $result = term($tokens, $allowed);
    while (operator($tokens[0] ?? null) === 'OR') {
        array_shift($tokens);
        $result = term($tokens, $allowed) || $result;
    }

    return $result;
}

/**
 * @param list<string> $tokens
 * @param list<string> $allowed lowercase
 */
function term(array &$tokens, array $allowed): bool
{
    $result = factor($tokens, $allowed);
    while (operator($tokens[0] ?? null) === 'AND') {
        array_shift($tokens);
        $result = factor($tokens, $allowed) && $result;
    }

    return $result;
}

/**
 * @param list<string> $tokens
 * @param list<string> $allowed lowercase
 */
function factor(array &$tokens, array $allowed): bool
{
    $token = array_shift($tokens) ?? throw new UnexpectedValueException('unexpected end of expression');
    if ($token === '(') {
        $result = satisfiable($tokens, $allowed);
        if (array_shift($tokens) !== ')') {
            throw new UnexpectedValueException('missing )');
        }
    } elseif ($token === ')' || operator($token) !== null) {
        throw new UnexpectedValueException("a licence expected, got {$token}");
    } else {
        $result = in_array(strtolower(rtrim($token, '+')), $allowed, true);
    }
    if (operator($tokens[0] ?? null) === 'WITH') {
        array_shift($tokens);
        $exception = array_shift($tokens) ?? '';
        // SPDX exception identifiers name themselves: LLVM-exception,
        // Classpath-exception-2.0, Linux-syscall-note. Anything else, such
        // as a licence, is refused rather than skipped.
        if (preg_match('/(^|-)exception($|-)|-note$/i', $exception) !== 1) {
            throw new UnexpectedValueException("WITH needs an exception, got {$exception}");
        }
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
    $result = satisfiable($tokens, array_map(strtolower(...), $allowed));
    if ($tokens !== []) {
        throw new UnexpectedValueException('trailing tokens: ' . implode(' ', $tokens));
    }

    return $result;
}

if (!isset($argv[1], $argv[2])) {
    fwrite(STDERR, "usage: php licenses.php METADATA.json PACKAGE...\n");
    exit(2);
}
$metadata = json_decode((string) file_get_contents($argv[1]), true, flags: JSON_THROW_ON_ERROR);
$roots = array_slice($argv, 2);

$packages = [];
foreach ($metadata['packages'] as $package) {
    $packages[$package['id']] = $package;
}
$nodes = [];
foreach ($metadata['resolve']['nodes'] as $node) {
    $nodes[$node['id']] = $node;
}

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

// Every package is looked up before anything is printed.
$rootIds = [];
foreach ($roots as $root) {
    $rootId = array_key_first(array_filter($packages, static fn(array $package): bool => $package['name'] === $root));
    if ($rootId === null) {
        fwrite(STDERR, "package {$root} is not in the metadata\n");
        exit(2);
    }
    $rootIds[$root] = $rootId;
}

$failures = [];
foreach ($rootIds as $root => $rootId) {
    // Dev dependencies are not part of what ships or builds the binary.
    $shipped = $reachable($rootId, [null], false);
    $buildTime = array_diff_key($reachable($rootId, [null, 'build'], true), $shipped);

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
}
// A crate several packages depend on fails once.
foreach (array_unique($failures) as $failure) {
    echo "FAIL  {$failure}\n";
}
exit($failures === [] ? 0 : 1);
