--TEST--
Rust creates, returns and accepts PHP objects
--FILE--
<?php
declare(strict_types=1);

use Ocean\Ext\Probe\Greeting;

// An object created in Rust and returned to PHP.
$greeting = ocean_probe_greet('Sadd');
var_dump($greeting::class, $greeting instanceof Greeting);
var_dump($greeting->salutation, $greeting->name, $greeting->message);
var_dump($greeting->shout());

// A wither returns a new instance and leaves the original unchanged.
$other = $greeting->withName('Ani');
var_dump($other->message, $greeting->message, $other !== $greeting);

// The same class can be instantiated from PHP.
$fromPhp = new Greeting('Halo', 'Budi');
var_dump($fromPhp->message);

// Objects go back into Rust, whichever side created them.
var_dump(ocean_probe_describe($greeting));
var_dump(ocean_probe_describe($fromPhp));

try {
    ocean_probe_describe(new stdClass());
} catch (TypeError $e) {
    echo $e::class, ': ', $e->getMessage(), "\n";
}

// A list of objects, as an ORM query would return.
$all = ocean_probe_greet_all(['a', 'b']);
var_dump(array_is_list($all), count($all));
foreach ($all as $item) {
    echo $item::class, ' ', $item->name, "\n";
}

// == compares values, === compares identity.
var_dump(ocean_probe_greet('A') == ocean_probe_greet('A'));
var_dump(ocean_probe_greet('A') == ocean_probe_greet('B'));
var_dump(ocean_probe_greet('A') === ocean_probe_greet('A'));

var_dump(json_encode($greeting));
?>
--EXPECT--
string(24) "Ocean\Ext\Probe\Greeting"
bool(true)
string(14) "Selamat datang"
string(4) "Sadd"
string(21) "Selamat datang, Sadd!"
string(21) "SELAMAT DATANG, SADD!"
string(20) "Selamat datang, Ani!"
string(21) "Selamat datang, Sadd!"
bool(true)
string(11) "Halo, Budi!"
string(29) "Sadd -> Selamat datang, Sadd!"
string(19) "Budi -> Halo, Budi!"
TypeError: Invalid value given for argument `greeting`.
bool(true)
int(2)
Ocean\Ext\Probe\Greeting a
Ocean\Ext\Probe\Greeting b
bool(true)
bool(false)
bool(false)
string(79) "{"salutation":"Selamat datang","name":"Sadd","message":"Selamat datang, Sadd!"}"
