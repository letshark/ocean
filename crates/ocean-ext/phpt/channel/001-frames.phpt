--TEST--
Channel: frames of 0 bytes to 16 MiB are read and written whole; a larger one is refused
--FILE--
<?php
declare(strict_types=1);

require __DIR__ . '/channel.inc';

use function Ocean\Ext\read_frame;
use function Ocean\Ext\write_frame;

[$channel, $peer] = open_pair();
$max = 16 * 1024 * 1024;
$large = str_repeat("\x00\xff", $max / 2);

echo "reads: 0 bytes, a few, binary, 16 MiB, two frames sent in one write\n";
foreach (['', 'hello', "\x00\r\n\xff", $large] as $payload) {
    $ticket = read_frame($channel);
    [$results] = exchange($peer, [$ticket], frame($payload));
    var_dump($results[$ticket] === $payload);
}
$first = read_frame($channel);
$second = read_frame($channel);
[$results] = exchange($peer, [$first, $second], frame('one') . frame('two'));
var_dump([$results[$first], $results[$second]]);

echo "a frame sent byte by byte\n";
$ticket = read_frame($channel);
$bytes = frame('slow');
$results = [];
for ($i = 0; $i < strlen($bytes); $i++) {
    fwrite($peer, $bytes[$i]);
    $results += Ocean\Ext\wait(5);
}
for ($i = 0; $i < 100 && !isset($results[$ticket]); $i++) {
    $results += Ocean\Ext\wait(5);
}
var_dump($results[$ticket]);

echo "writes: 0 bytes, a few, 16 MiB\n";
foreach (['', 'world', $large] as $payload) {
    $ticket = write_frame($channel, frame($payload));
    [$results, $received] = exchange($peer, [$ticket], '', 4 + strlen($payload));
    var_dump($results[$ticket], $received === frame($payload));
}

echo "write_frame() refuses what is not one whole frame of at most 16 MiB\n";
foreach ([
    'empty' => '',
    'short prefix' => "\x00\x00\x00",
    'prefix too long' => pack('N', 3) . 'ab',
    'prefix too short' => pack('N', 1) . 'ab',
    'over 16 MiB' => frame($large . 'x'),
] as $label => $bytes) {
    try {
        write_frame($channel, $bytes);
        echo "{$label}: written\n";
    } catch (ValueError $e) {
        echo "{$label}: ", $e->getMessage(), "\n";
    }
}

echo "a frame that announces more than 16 MiB fails the read, and every later one\n";
$ticket = read_frame($channel);
[$results] = exchange($peer, [$ticket], pack('N', $max + 1));
$again = read_frame($channel);
[$more] = exchange($peer, [$again]);
var_dump($results[$ticket], $more[$again], ocean_probe_live_operations());
?>
--EXPECT--
reads: 0 bytes, a few, binary, 16 MiB, two frames sent in one write
bool(true)
bool(true)
bool(true)
bool(true)
array(2) {
  [0]=>
  string(3) "one"
  [1]=>
  string(3) "two"
}
a frame sent byte by byte
string(4) "slow"
writes: 0 bytes, a few, 16 MiB
NULL
bool(true)
NULL
bool(true)
NULL
bool(true)
write_frame() refuses what is not one whole frame of at most 16 MiB
empty: Ocean\Ext\write_frame(): Argument #2 ($frame) must be a whole frame: a big-endian u32 payload length, then the payload
short prefix: Ocean\Ext\write_frame(): Argument #2 ($frame) must be a whole frame: a big-endian u32 payload length, then the payload
prefix too long: Ocean\Ext\write_frame(): Argument #2 ($frame) must be a whole frame: a big-endian u32 payload length, then the payload
prefix too short: Ocean\Ext\write_frame(): Argument #2 ($frame) must be a whole frame: a big-endian u32 payload length, then the payload
over 16 MiB: Ocean\Ext\write_frame(): Argument #2 ($frame) must hold a payload of at most 16 MiB
a frame that announces more than 16 MiB fails the read, and every later one
int(2)
int(2)
int(0)
