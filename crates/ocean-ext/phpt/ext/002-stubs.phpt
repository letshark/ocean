--TEST--
stubs/ocean.php declares exactly what the extension registers
--SKIPIF--
<?php
if (!function_exists('shell_exec')) {
    die('skip shell_exec is disabled');
}
?>
--FILE--
<?php
declare(strict_types=1);

require __DIR__ . '/../surface.inc';

$extension = new ReflectionExtension('ocean');
$registered = ocean_surface(array_values($extension->getFunctions()), array_values($extension->getClasses()));

// The stubs as a PHP without the extension (-n: no ini file) declares
// them: with it loaded, they would clash.
$output = shell_exec(implode(' ', array_map(escapeshellarg(...), [
    PHP_BINARY,
    '-n',
    __DIR__ . '/../stub-surface.php',
    __DIR__ . '/../../../../stubs/ocean.php',
])));
$declared = json_decode(is_string($output) ? $output : 'null', true, flags: JSON_THROW_ON_ERROR);

var_dump($registered === $declared);
if ($registered !== $declared) {
    echo "registered by the extension:\n", implode("\n", $registered), "\n";
    echo "declared by stubs/ocean.php:\n", implode("\n", $declared ?? []), "\n";
}
// The surface itself, so that a change to it is a change to this test.
echo implode("\n", $registered), "\n";
?>
--EXPECT--
bool(true)
final class Ocean\Ext\Channel
final class Ocean\Ext\ExtensionException extends Exception implements Stringable, Throwable
function Ocean\Ext\cancel(int $ticket): bool
function Ocean\Ext\channel(int $input, int $output): Ocean\Ext\Channel
function Ocean\Ext\read_frame(Ocean\Ext\Channel $channel): int
function Ocean\Ext\timer(int $milliseconds): int
function Ocean\Ext\version(): string
function Ocean\Ext\wait(int $milliseconds): array
function Ocean\Ext\write_frame(Ocean\Ext\Channel $channel, string $frame): int
method Ocean\Ext\Channel::__construct() public
