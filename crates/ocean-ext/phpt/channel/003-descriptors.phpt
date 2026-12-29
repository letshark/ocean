--TEST--
Channel: opened on duplicates of open Unix sockets only; an opaque handle; a forked child gets code 1 and leaves the parent's channel working
--SKIPIF--
<?php if (!extension_loaded('pcntl')) die('skip needs pcntl'); ?>
--FILE--
<?php
declare(strict_types=1);

require __DIR__ . '/channel.inc';

use Ocean\Ext\Channel;
use Ocean\Ext\ExtensionException;

use function Ocean\Ext\channel;
use function Ocean\Ext\read_frame;
use function Ocean\Ext\write_frame;

echo "numbers that are no descriptor, and descriptors that are not open\n";
// The runtime first: starting it would open descriptors, which could
// take the numbers closed below.
Ocean\Ext\cancel(Ocean\Ext\timer(0));
[$ours, $theirs] = ocean_probe_socket_pair();
ocean_probe_close($ours);
ocean_probe_close($theirs);
foreach ([[-1, 0], [0, PHP_INT_MAX], [$ours, $ours], [1 << 30, 1 << 30]] as [$input, $output]) {
    try {
        channel($input, $output);
        echo "opened\n";
    } catch (ValueError | ExtensionException $e) {
        echo $e::class, ' ', $e->getCode(), ': ', $e->getMessage(), "\n";
    }
}

echo "a descriptor that is no Unix socket\n";
[$read, $write] = ocean_probe_pipe();
try {
    channel($read, $write);
    echo "opened\n";
} catch (ExtensionException $e) {
    echo $e::class, ' ', $e->getCode(), ': ', $e->getMessage(), "\n";
}
var_dump(ocean_probe_close($read), ocean_probe_close($write));

echo "the channel works on a duplicate: the original descriptor closed first\n";
[$channel, $peer] = open_pair();
$ticket = write_frame($channel, frame('still here'));
[$results, $received] = exchange($peer, [$ticket], '', 14);
var_dump($results[$ticket], $received === frame('still here'));

echo "only channel() creates a Channel\n";
try {
    new Channel();
} catch (Exception $e) {
    echo $e::class, ': ', $e->getMessage(), "\n";
}
$class = new ReflectionClass(Channel::class);
var_dump($class->isFinal(), $class->isInternal());

echo "a forked child gets code 1 from the channel, and its exit leaves the parent's channel alone\n";
// With no operation running, the child's exit drops the last reference
// to its copy of the channel. Closing that copy as the parent would
// removes the socket from the epoll instance the two share, and the
// parent would never hear another frame: the child leaks it instead.
var_dump(in_child($channel));
$ticket = read_frame($channel);
[$results] = exchange($peer, [$ticket], frame('after one fork'));
var_dump($results[$ticket]);

echo "the same while a read waits in the parent, on a channel PHP no longer holds\n";
// Now only the waiting read holds that channel, inside the runtime the
// child inherited: module shutdown leaks that runtime in the child, rather
// than drop the read, and the channel, with it.
[$other, $otherPeer] = open_pair();
$pending = read_frame($other);
Ocean\Ext\wait(10);
unset($other);
var_dump(in_child($channel));
[$results] = exchange($otherPeer, [$pending], frame('after the other'));
var_dump($results[$pending]);

/** Forks a child that tries the channel, prints what it got, and exits; returns its exit status. */
function in_child(Channel $channel): int
{
    $pid = pcntl_fork();
    if ($pid === 0) {
        $codes = [];
        foreach ([static fn () => read_frame($channel), static fn () => write_frame($channel, frame('x'))] as $call) {
            try {
                $call();
                $codes[] = 'none';
            } catch (ExtensionException $e) {
                $codes[] = $e->getCode();
            }
        }
        echo 'child: ', implode(' ', $codes), "\n";
        exit(0);
    }
    pcntl_waitpid($pid, $status);

    return pcntl_wexitstatus($status);
}
?>
--EXPECTF--
numbers that are no descriptor, and descriptors that are not open
ValueError 0: Ocean\Ext\channel(): Argument #1 ($input) must be a file descriptor number
ValueError 0: Ocean\Ext\channel(): Argument #2 ($output) must be a file descriptor number
Ocean\Ext\ExtensionException 4: cannot open the channel: Bad file descriptor (os error %d)
Ocean\Ext\ExtensionException 4: cannot open the channel: Bad file descriptor (os error %d)
a descriptor that is no Unix socket
Ocean\Ext\ExtensionException 4: cannot open the channel: Socket operation on non-socket (os error %d)
bool(true)
bool(true)
the channel works on a duplicate: the original descriptor closed first
NULL
bool(true)
only channel() creates a Channel
Exception: You cannot instantiate this class from PHP.
bool(true)
bool(true)
a forked child gets code 1 from the channel, and its exit leaves the parent's channel alone
child: 1 1
int(0)
string(14) "after one fork"
the same while a read waits in the parent, on a channel PHP no longer holds
child: 1 1
int(0)
string(15) "after the other"
