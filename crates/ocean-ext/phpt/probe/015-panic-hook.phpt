--TEST--
The panic hook writes a panic as one line on stderr, before PHP sees the Error
--FILE--
<?php
declare(strict_types=1);

// The runtime logs a worker's stderr line by line, so a panic must stay
// on one line even when its message has several.
try {
    ocean_probe_panic("first line\nsecond line");
} catch (Error $e) {
    echo 'caught: ', json_encode($e->getMessage()), "\n";
}
echo "still running\n";
?>
--EXPECTF--
ocean: Rust panic at %s:%d: first line\nsecond line
caught: "Rust panic: first line\nsecond line"
still running
