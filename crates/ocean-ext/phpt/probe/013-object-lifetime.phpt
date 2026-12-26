--TEST--
Rust data behind a PHP object is dropped when the last reference goes away
--FILE--
<?php
declare(strict_types=1);

use Ocean\Ext\Probe\Greeting;

function live(string $label): void
{
    echo $label, ': ', ocean_probe_live_greetings(), "\n";
}

live('start');

$greeting = ocean_probe_greet('a');
live('one object');
unset($greeting);
live('after unset');

$list = ocean_probe_greet_all(array_fill(0, 1000, 'x'));
live('list of 1000');
unset($list);
live('after list unset');

$fromPhp = new Greeting('Halo', 'b');
live('created with new');
$fromPhp = null;
live('after reassign');

function scoped(): string
{
    $first = ocean_probe_greet('s');
    // Passing an object into Rust borrows it; it must not be freed twice.
    ocean_probe_describe($first);

    return $first->withName('t')->message;
}
scoped();
live('after leaving scope');

try {
    new Greeting('only one argument');
} catch (ArgumentCountError) {
}
try {
    new Greeting('Halo', "\xff");
} catch (TypeError) {
}
live('after failed constructors');

for ($i = 0; $i < 100_000; $i++) {
    ocean_probe_greet("n$i")->withName('m')->shout();
}
live('after 100000 temporaries');
?>
--EXPECT--
start: 0
one object: 1
after unset: 0
list of 1000: 1000
after list unset: 0
created with new: 1
after reassign: 0
after leaving scope: 0
after failed constructors: 0
after 100000 temporaries: 0
