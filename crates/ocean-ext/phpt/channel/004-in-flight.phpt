--TEST--
Channel: reads and writes in flight together; frames never interleave; a cancelled read loses nothing; a cancelled write still ends whole
--FILE--
<?php
declare(strict_types=1);

require __DIR__ . '/channel.inc';

use function Ocean\Ext\cancel;
use function Ocean\Ext\read_frame;
use function Ocean\Ext\wait;
use function Ocean\Ext\write_frame;

[$channel, $peer] = open_pair();

echo "a read waits while eight writes of 1 MiB run, then a frame arrives for it\n";
$read = read_frame($channel);
$writes = [];
$sizes = 0;
foreach (range(1, 8) as $i) {
    $payload = str_repeat(chr(64 + $i), 1 << 20);
    $writes[] = write_frame($channel, frame($payload));
    $sizes += 4 + strlen($payload);
}
[$results, $received] = exchange($peer, $writes, '', $sizes);
var_dump(isset($results[$read]));
// Each frame arrived whole: one byte repeated, not mixed with another's.
$payloads = payloads($received);
$letters = array_map(static fn (string $p): string => strlen($p) === 1 << 20 && trim($p, $p[0]) === '' ? $p[0] : 'mixed', $payloads);
sort($letters);
echo implode('', $letters), "\n";
[$results] = exchange($peer, [$read], frame('for the read'));
var_dump($results[$read]);

echo "a read cancelled inside a frame loses nothing\n";
$read = read_frame($channel);
$bytes = frame('split in two');
exchange($peer, [], substr($bytes, 0, 7));
wait(20);
var_dump(cancel($read), ocean_probe_live_operations());
$read = read_frame($channel);
[$results] = exchange($peer, [$read], substr($bytes, 7));
var_dump($results[$read]);

echo "a write cancelled while it runs still writes its frame whole, before the next\n";
$big = str_repeat('W', 4 << 20);
$write = write_frame($channel, frame($big));
wait(5);
var_dump(cancel($write));
// Only the cancelled write is left, and the peer reads nothing: wait()
// still runs the runtime for it, the whole time, rather than return.
$start = hrtime(true);
var_dump(wait(50), hrtime(true) - $start >= 40_000_000);
$next = write_frame($channel, frame('next'));
[$results, $received] = exchange($peer, [$next], '', 4 + strlen($big) + 8);
var_dump(isset($results[$write]), $results[$next], payloads($received) === [$big, 'next']);

echo "nothing is left running\n";
var_dump(ocean_probe_live_operations(), wait(0));
?>
--EXPECT--
a read waits while eight writes of 1 MiB run, then a frame arrives for it
bool(false)
ABCDEFGH
string(12) "for the read"
a read cancelled inside a frame loses nothing
bool(true)
int(0)
string(12) "split in two"
a write cancelled while it runs still writes its frame whole, before the next
bool(true)
array(0) {
}
bool(true)
bool(false)
NULL
bool(true)
nothing is left running
int(0)
array(0) {
}
