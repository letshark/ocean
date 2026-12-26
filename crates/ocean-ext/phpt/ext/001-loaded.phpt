--TEST--
The ocean extension is loaded on PHP 8.5.12+ NTS and reports Ocean's version
--FILE--
<?php
declare(strict_types=1);

var_dump(extension_loaded('ocean'));
var_dump(version_compare(PHP_VERSION, '8.5.12', '>='), PHP_ZTS);

$version = new ReflectionFunction('Ocean\Ext\version');
var_dump(
    $version->isInternal(),
    $version->getExtensionName(),
    $version->getNamespaceName(),
    (string) $version->getReturnType(),
);

// phpversion('ocean') and Ocean\Ext\version() are the workspace version
// (ADR-0021 point 2).
$manifest = file_get_contents(__DIR__ . '/../../../../Cargo.toml');
preg_match('/^\[workspace\.package\]\n(?:[^\[].*\n)*?version = "([^"]+)"/m', $manifest, $match);
var_dump(\Ocean\Ext\version() === $match[1], phpversion('ocean') === $match[1]);
?>
--EXPECT--
bool(true)
bool(true)
bool(false)
bool(true)
string(5) "ocean"
string(9) "Ocean\Ext"
string(6) "string"
bool(true)
bool(true)
