--TEST--
Rust functions stay strict even when the caller is in coercive mode
--FILE--
<?php
// No strict_types: native functions coerce here, Rust functions do not.

try {
    var_dump(ocean_probe_echo_int('12'));
} catch (TypeError $e) {
    echo $e::class, ': ', $e->getMessage(), "\n";
}

try {
    var_dump(ocean_probe_echo_string(5));
} catch (TypeError $e) {
    echo $e::class, ': ', $e->getMessage(), "\n";
}

var_dump(strlen(5));
?>
--EXPECT--
TypeError: Invalid value given for argument `value`.
TypeError: Invalid value given for argument `value`.
int(1)
