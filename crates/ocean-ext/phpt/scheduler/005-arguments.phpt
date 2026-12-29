--TEST--
Scheduler: a negative duration is a ValueError, and the extension's exception is final and native
--FILE--
<?php
declare(strict_types=1);

use function Ocean\Ext\timer;
use function Ocean\Ext\wait;

foreach ([static fn () => timer(-1), static fn () => wait(-1), static fn () => timer(PHP_INT_MIN)] as $call) {
    try {
        $call();
        echo "no error\n";
    } catch (ValueError $e) {
        echo $e::class, ' ', $e->getCode(), ': ', $e->getMessage(), "\n";
    }
}

// Nothing was started by the failed calls.
var_dump(wait(0), ocean_probe_live_operations());

$class = new ReflectionClass(Ocean\Ext\ExtensionException::class);
var_dump($class->isFinal(), $class->isInternal(), $class->getParentClass()->getName());
// The native Exception handler: file, line and trace.
$exception = new Ocean\Ext\ExtensionException('test', 1);
var_dump($exception->getLine() === __LINE__ - 1, $exception->getFile() === __FILE__);
?>
--EXPECT--
ValueError 0: Ocean\Ext\timer(): Argument #1 ($milliseconds) must be greater than or equal to 0
ValueError 0: Ocean\Ext\wait(): Argument #1 ($milliseconds) must be greater than or equal to 0
ValueError 0: Ocean\Ext\timer(): Argument #1 ($milliseconds) must be greater than or equal to 0
array(0) {
}
int(0)
bool(true)
bool(true)
string(9) "Exception"
bool(true)
bool(true)
