--TEST--
Scalars survive the PHP -> Rust -> PHP round trip without loss
--FILE--
<?php
declare(strict_types=1);

var_dump(ocean_probe_echo_int(PHP_INT_MAX));
var_dump(ocean_probe_echo_int(PHP_INT_MIN));

var_dump(ocean_probe_echo_float(0.1) === 0.1);
var_dump(ocean_probe_echo_float(-0.0));
var_dump(ocean_probe_echo_float(INF));
var_dump(is_nan(ocean_probe_echo_float(NAN)));

var_dump(ocean_probe_echo_bool(true));
var_dump(ocean_probe_echo_bool(false));

var_dump(ocean_probe_echo_string(''));
var_dump(ocean_probe_echo_string('Selamat pagi 🌊'));
// NUL bytes are preserved in both directions.
var_dump(bin2hex(ocean_probe_echo_string("a\0b")));

var_dump(ocean_probe_echo_nullable_int(7));
var_dump(ocean_probe_echo_nullable_int(null));
var_dump(ocean_probe_echo_nullable_int());
?>
--EXPECT--
int(9223372036854775807)
int(-9223372036854775808)
bool(true)
float(-0)
float(INF)
bool(true)
bool(true)
bool(false)
string(0) ""
string(17) "Selamat pagi 🌊"
string(6) "610062"
int(7)
NULL
NULL
