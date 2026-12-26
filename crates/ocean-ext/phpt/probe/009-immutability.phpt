--TEST--
Greeting cannot be modified, extended with dynamic properties, cloned or serialized
--FILE--
<?php
declare(strict_types=1);

$greeting = ocean_probe_greet('Sadd');

$attempts = [
    // Native readonly properties throw Error "Cannot modify readonly
    // property"; a getter-only Rust property throws a plain Exception.
    'write' => function () use ($greeting): void { $greeting->name = 'X'; },
    'dynamic property' => function () use ($greeting): void { $greeting->extra = 1; },
    'unset' => function () use ($greeting): void { unset($greeting->name); },
    'clone' => function () use ($greeting): void { $copy = clone $greeting; },
    'serialize' => function () use ($greeting): void { serialize($greeting); },
];

foreach ($attempts as $label => $attempt) {
    try {
        $attempt();
        echo $label, ": allowed\n";
    } catch (Throwable $e) {
        echo $label, ': ', $e::class, ': ', $e->getMessage(), "\n";
    }
}

var_dump($greeting->name);
?>
--EXPECT--
write: Exception: No setter available for this property.
dynamic property: Error: Cannot create dynamic property Ocean\Ext\Probe\Greeting::$extra
unset: Error: Cannot unset property Ocean\Ext\Probe\Greeting::$name
clone: Error: Trying to clone an uncloneable object of class Ocean\Ext\Probe\Greeting
serialize: Exception: Serialization of 'Ocean\Ext\Probe\Greeting' is not allowed
string(4) "Sadd"
