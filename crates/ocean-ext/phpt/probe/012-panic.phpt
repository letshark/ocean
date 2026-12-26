--TEST--
A Rust panic becomes a PHP Error and the process keeps running
--CAPTURE_STDIO--
STDOUT STDERR
--FILE--
<?php
declare(strict_types=1);

// The panic hook writes one line to stderr per panic; stderr is captured
// too, so the thousand panics below stay out of the test run's output.

try {
    ocean_probe_panic('boom');
} catch (Error $e) {
    echo $e::class, ': ', $e->getMessage(), ' line ', $e->getLine(), "\n";
}

// It is an Error, so code that only catches Exception does not swallow it.
try {
    try {
        ocean_probe_panic('not an exception');
    } catch (Exception) {
        echo "caught as Exception\n";
    }
} catch (Error $e) {
    echo 'caught as Error: ', $e->getMessage(), "\n";
}

// Repeated panics leave the extension usable and do not grow memory.
$before = memory_get_usage();
for ($i = 0; $i < 1000; $i++) {
    try {
        ocean_probe_panic("panic $i");
    } catch (Error) {
    }
}
var_dump(memory_get_usage() - $before < 64 * 1024);
var_dump(ocean_probe_parse_port('443'));

echo "uncaught:\n";
ocean_probe_panic('uncaught');
echo "not reached\n";
?>
--EXPECTF--
ocean: Rust panic at %s:%d: boom
Error: Rust panic: boom line 8
ocean: Rust panic at %s:%d: not an exception
caught as Error: Rust panic: not an exception
%A
bool(true)
int(443)
uncaught:
ocean: Rust panic at %s:%d: uncaught

Fatal error: Uncaught Error: Rust panic: uncaught in %s012-panic.php:36
Stack trace:
#0 %s012-panic.php(36): ocean_probe_panic('uncaught')
#1 {main}
  thrown in %s012-panic.php on line 36
