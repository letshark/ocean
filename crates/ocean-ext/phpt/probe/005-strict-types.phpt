--TEST--
Wrong argument types throw TypeError under strict_types
--FILE--
<?php
declare(strict_types=1);

function attempt(string $label, Closure $call): void
{
    try {
        echo $label, ': ';
        var_dump($call());
    } catch (TypeError $e) {
        echo $e::class, ': ', $e->getMessage(), "\n";
    }
}

// The only allowed conversion is int -> float, as in native PHP.
attempt('float(1)', fn () => ocean_probe_echo_float(1));

// Unlike native functions, the message does not name the expected and
// given types.
attempt('int("1")', fn () => ocean_probe_echo_int('1'));
attempt('int(1.0)', fn () => ocean_probe_echo_int(1.0));
attempt('int(null)', fn () => ocean_probe_echo_int(null));
attempt('int(true)', fn () => ocean_probe_echo_int(true));
attempt('float("1.5")', fn () => ocean_probe_echo_float('1.5'));
attempt('bool(1)', fn () => ocean_probe_echo_bool(1));
attempt('string(5)', fn () => ocean_probe_echo_string(5));
attempt('string(object)', fn () => ocean_probe_echo_string(new stdClass()));
attempt('nullable("1")', fn () => ocean_probe_echo_nullable_int('1'));
attempt('list("x")', fn () => ocean_probe_echo_int_list('x'));
attempt('list([1, "2"])', fn () => ocean_probe_echo_int_list([1, '2']));

// Rust String must be valid UTF-8; binary PHP strings are rejected.
attempt('string(invalid UTF-8)', fn () => ocean_probe_echo_string("\xff\xfe"));
?>
--EXPECT--
float(1): float(1)
int("1"): TypeError: Invalid value given for argument `value`.
int(1.0): TypeError: Invalid value given for argument `value`.
int(null): TypeError: Invalid value given for argument `value`.
int(true): TypeError: Invalid value given for argument `value`.
float("1.5"): TypeError: Invalid value given for argument `value`.
bool(1): TypeError: Invalid value given for argument `value`.
string(5): TypeError: Invalid value given for argument `value`.
string(object): TypeError: Invalid value given for argument `value`.
nullable("1"): TypeError: Invalid value given for argument `value`.
list("x"): TypeError: Invalid value given for argument `values`.
list([1, "2"]): TypeError: Invalid value given for argument `values`.
string(invalid UTF-8): TypeError: Invalid value given for argument `value`.
