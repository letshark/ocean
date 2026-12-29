--TEST--
Channel: a peer that closes ends the input between frames (null) or inside one (code 1), and fails writes (code 4)
--FILE--
<?php
declare(strict_types=1);

require __DIR__ . '/channel.inc';

use function Ocean\Ext\read_frame;
use function Ocean\Ext\write_frame;

echo "closed between frames: the frame before it, then null, and null again\n";
[$channel, $peer] = open_pair();
$ticket = read_frame($channel);
[$results] = exchange($peer, [$ticket], frame('last'));
fclose($peer);
$end = read_frame($channel);
$again = read_frame($channel);
[$more] = exchange(null, [$end, $again]);
var_dump($results[$ticket], $more[$end], $more[$again]);

echo "closed inside a frame: code 1, and code 1 again\n";
[$channel, $peer] = open_pair();
$ticket = read_frame($channel);
[$results] = exchange($peer, [], substr(frame('cut short'), 0, 6));
fclose($peer);
$again = read_frame($channel);
[$more] = exchange(null, [$ticket, $again]);
var_dump($more[$ticket], $more[$again]);

echo "closed before a write: code 4, and code 4 again\n";
[$channel, $peer] = open_pair();
fclose($peer);
$ticket = write_frame($channel, frame('nobody reads this'));
[$results] = exchange(null, [$ticket]);
$again = write_frame($channel, frame('nor this'));
[$more] = exchange(null, [$again]);
var_dump($results[$ticket], $more[$again]);

var_dump(ocean_probe_live_operations());
?>
--EXPECT--
closed between frames: the frame before it, then null, and null again
string(4) "last"
NULL
NULL
closed inside a frame: code 1, and code 1 again
int(1)
int(1)
closed before a write: code 4, and code 4 again
int(4)
int(4)
int(0)
