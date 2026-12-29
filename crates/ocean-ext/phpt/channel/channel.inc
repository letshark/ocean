<?php

declare(strict_types=1);

// Helpers for the channel's tests. The extension's end is opened with
// Ocean\Ext\channel() on one end of a socket pair; the test plays the
// runtime on the other end, through a non-blocking PHP stream. Operations
// progress only inside wait(), so the helpers alternate wait() with the
// peer's reads and writes.

use Ocean\Ext\Channel;

use function Ocean\Ext\channel;
use function Ocean\Ext\wait;

/** A frame: the big-endian u32 length of $payload, then $payload. */
function frame(string $payload): string
{
    return pack('N', strlen($payload)) . $payload;
}

/**
 * A channel on one end of a new socket pair, and the other end as a
 * non-blocking stream. Only the channel's duplicate and the stream keep
 * the pair open, so closing the stream ends the channel's input.
 *
 * @return array{Channel, resource}
 */
function open_pair(): array
{
    [$ours, $theirs] = ocean_probe_socket_pair();
    $channel = channel($ours, $ours);
    ocean_probe_close($ours);
    $peer = fopen("php://fd/{$theirs}", 'r+');
    ocean_probe_close($theirs);
    stream_set_blocking($peer, false);

    return [$channel, $peer];
}

/**
 * Drives the extension and the peer until every ticket in $tickets has
 * a result, $send is written and $expect bytes are read. Fails the test
 * after 30 s, or 300 s under valgrind. With no peer (null), only drives
 * the extension.
 *
 * @param resource|null $peer
 * @param list<int>     $tickets
 *
 * @return array{array<int, mixed>, string} the tickets' results, and what the peer read
 */
function exchange(mixed $peer, array $tickets, string $send = '', int $expect = 0): array
{
    $results = [];
    $received = '';
    // run-tests.php sets USE_ZEND_ALLOC=0 under valgrind, which runs PHP
    // many times slower: 16 MiB through the peer's reads then takes longer.
    $deadline = hrtime(true) + (getenv('USE_ZEND_ALLOC') === '0' ? 300 : 30) * 1_000_000_000;
    while (count(array_intersect_key($results, array_flip($tickets))) < count($tickets)
        || $send !== ''
        || strlen($received) < $expect
    ) {
        if (hrtime(true) > $deadline) {
            echo 'exchange timed out: ', count($results), ' of ', count($tickets), ' results, ',
                strlen($send), ' bytes left to send, ', strlen($received), " of {$expect} received\n";
            exit(1);
        }
        if ($send !== '') {
            $written = fwrite($peer, $send);
            if ($written === false) {
                echo "the peer cannot write\n";
                exit(1);
            }
            $send = substr($send, $written);
        }
        $results += wait(5);
        while ($peer !== null && strlen($received) < $expect && ($chunk = fread($peer, 1 << 20)) !== false && $chunk !== '') {
            $received .= $chunk;
        }
    }

    return [$results, $received];
}

/** Splits $bytes into frames' payloads; anything left is reported. */
function payloads(string $bytes): array
{
    $payloads = [];
    while (strlen($bytes) >= 4) {
        $length = unpack('N', $bytes)[1];
        if (strlen($bytes) < 4 + $length) {
            break;
        }
        $payloads[] = substr($bytes, 4, $length);
        $bytes = substr($bytes, 4 + $length);
    }
    if ($bytes !== '') {
        echo 'left over: ', strlen($bytes), " bytes\n";
    }

    return $payloads;
}
