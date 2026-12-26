--TEST--
A Rust Err becomes a typed PHP exception with a per-variant code and a trace
--FILE--
<?php
declare(strict_types=1);

use Ocean\Ext\Probe\PortException;

var_dump(ocean_probe_parse_port('8080'));
var_dump(ocean_probe_parse_port('65535'));

foreach (['', 'abc', '-1', '0', '70000'] as $input) {
    try {
        ocean_probe_parse_port($input);
    } catch (PortException $e) {
        $kind = match ($e->getCode()) {
            1 => 'empty',
            2 => 'not a number',
            3 => 'out of range',
        };
        echo $kind, ': ', $e->getMessage(), "\n";
    }
}

// The exception points at the PHP caller and carries the stack trace.
function readPort(string $value): int
{
    return ocean_probe_parse_port($value);
}

try {
    readPort('x');
} catch (PortException $e) {
    echo basename($e->getFile()), ':', $e->getLine(), "\n";
    echo $e->getTraceAsString(), "\n";
}

// The class behaves like a native exception class.
$class = new ReflectionClass(PortException::class);
var_dump($class->getParentClass()->getName(), $class->isFinal(), $class->isInternal());

try {
    throw new PortException('thrown from PHP', 7);
} catch (PortException $e) {
    echo $e->getMessage(), ' ', $e->getCode(), ' line ', $e->getLine(), "\n";
}

echo 'returns ', (new ReflectionFunction('ocean_probe_parse_port'))->getReturnType(), "\n";
?>
--EXPECTF--
int(8080)
int(65535)
empty: port is empty
not a number: port "abc" is not a number
not a number: port "-1" is not a number
out of range: port 0 is outside 1..=65535
out of range: port 70000 is outside 1..=65535
011-result-exception.php:25
#0 %s011-result-exception.php(25): ocean_probe_parse_port('x')
#1 %s011-result-exception.php(29): readPort('x')
#2 {main}
string(9) "Exception"
bool(true)
bool(true)
thrown from PHP 7 line 40
returns int
