--TEST--
Signatures support arity checks, named arguments and reflection
--FILE--
<?php
declare(strict_types=1);

try {
    ocean_probe_echo_int();
} catch (ArgumentCountError $e) {
    echo $e::class, ': ', $e->getMessage(), "\n";
}

try {
    ocean_probe_echo_int(1, 2);
} catch (ArgumentCountError $e) {
    echo $e::class, ': ', $e->getMessage(), "\n";
}

var_dump(ocean_probe_echo_int(value: 5));

try {
    ocean_probe_echo_int(nope: 5);
} catch (Error $e) {
    echo $e::class, ': ', $e->getMessage(), "\n";
}

$fn = new ReflectionFunction('ocean_probe_echo_nullable_int');
$param = $fn->getParameters()[0];
echo $param->getName(), ' ', $param->getType(), ' ';
var_dump($param->isOptional(), $param->getDefaultValue());
echo 'returns ', $fn->getReturnType(), "\n";

$fn = new ReflectionFunction('ocean_probe_word_lengths');
echo $fn->getParameters()[0]->getType(), ' -> ', $fn->getReturnType(), "\n";
?>
--EXPECT--
ArgumentCountError: ocean_probe_echo_int() expects exactly 1 argument, 0 given
ArgumentCountError: ocean_probe_echo_int() expects exactly 1 argument, 2 given
int(5)
Error: Unknown named parameter $nope
value ?int bool(true)
NULL
returns ?int
array -> array
