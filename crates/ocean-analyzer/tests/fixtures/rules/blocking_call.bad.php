<?php

declare(strict_types=1);

namespace Fixture\BlockingCallBad;

use Ocean\Lint\Allow;

use function sleep as pause;

final class LegacyPdo extends \PDO {}

function timers(): void
{
    sleep(1); // expect: blocking-call
    \usleep(10); // expect: blocking-call
    pause(1); // expect: blocking-call
    $name = 'sleep';
    $name(1); // expect: blocking-call
}

/**
 * @return list<\Closure>
 */
function callables(): array
{
    return [sleep(...), usleep(...)]; // expect: blocking-call, blocking-call
}

function network(\CurlHandle $curl): void
{
    echo file_get_contents('https://example.com/'); // expect: blocking-call
    echo fopen('http://example.com/feed', 'r') === false ? 'closed' : 'open'; // expect: blocking-call
    echo curl_exec($curl) === false ? 'failed' : 'done'; // expect: blocking-call
    echo stream_socket_client('tcp://db:5432') === false ? 'refused' : 'open'; // expect: blocking-call
    echo gethostbyname('db'); // expect: blocking-call
}

function database(): void
{
    $pdo = new \PDO('pgsql:host=db'); // expect: blocking-call
    echo $pdo->query('SELECT 1') === false ? 'failed' : 'done'; // expect: blocking-call
    $statement = $pdo->prepare('SELECT ?'); // expect: blocking-call
    echo $statement !== false && $statement->execute([1]) ? 'done' : 'failed'; // expect: blocking-call
    $legacy = new LegacyPdo('pgsql:host=db'); // expect: blocking-call
    echo $legacy->exec('DELETE FROM jobs'); // expect: blocking-call
}

#[Allow('unused-result', reason: 'an allowance for another lint does not cover this one')]
function otherLint(): void
{
    usleep(1); // expect: blocking-call
}

function notFollowed(string $url): void
{
    call_user_func('usleep', 1); // gap: blocking-call (a function name passed as a callable string is not followed)
    echo file_get_contents($url); // gap: blocking-call (only a literal URL proves the call reaches the network)
}

function processes(): void
{
    echo shell_exec('ls'); // expect: blocking-call
    echo exec('ls'); // expect: blocking-call
    echo `ls`; // expect: blocking-call, deprecated-shell-execute-string, no-shell-execute-string
    $pipes = [];
    $process = proc_open(['ls'], [], $pipes); // expect: blocking-call
    echo $process === false ? 'failed' : proc_close($process); // expect: blocking-call
}

function mysqliAndPgsql(\mysqli $mysqli, \PgSql\Connection $pg): void
{
    echo $mysqli->query('SELECT 1') === false ? 'failed' : 'done'; // expect: blocking-call
    echo mysqli_query($mysqli, 'SELECT 1') === false ? 'failed' : 'done'; // expect: blocking-call
    $statement = $mysqli->prepare('SELECT ?'); // expect: blocking-call
    echo $statement !== false && $statement->execute([1]) ? 'done' : 'failed'; // expect: blocking-call
    echo pg_query_params($pg, 'SELECT $1', [1]) === false ? 'failed' : 'done'; // expect: blocking-call
}

/**
 * PHP 8.4's PDO::connect(), anonymous subclasses, method callables, and
 * classes that connect or open a URL in their constructor.
 *
 * @return list<object>
 */
function connections(\mysqli $mysqli): array
{
    $pdo = \PDO::connect('pgsql:host=db'); // expect: blocking-call

    return [
        $pdo,
        LegacyPdo::connect('pgsql:host=db'), // expect: blocking-call
        new class ('pgsql:host=db') extends \PDO {}, // expect: blocking-call
        new class ('db') extends \mysqli {}, // expect: blocking-call
        $pdo->query(...), // expect: blocking-call
        $mysqli->query(...), // expect: blocking-call
        new \SoapClient('https://example.com/service?wsdl'), // expect: blocking-call
        new \SplFileObject('https://example.com/data.csv'), // expect: blocking-call
        new \SplFileObject('/tmp/data.csv'),
    ];
}

function locksAndFiles(): void
{
    $lock = fopen('/tmp/app.lock', 'c');
    echo $lock !== false && flock($lock, LOCK_EX) ? 'locked' : 'not locked'; // expect: blocking-call
    echo ftp_connect('ftp.example.com') === false ? 'refused' : 'open'; // expect: blocking-call
    echo simplexml_load_file('https://example.com/feed.xml') === false ? 'none' : 'feed'; // expect: blocking-call
}

function moreNetwork(): void
{
    echo file_put_contents('https://example.com/upload', 'data'); // expect: blocking-call
    echo copy('/tmp/report.csv', 'ftp://files.example.com/report.csv') ? 'copied' : 'failed'; // expect: blocking-call
    echo copy('/tmp/a', '/tmp/b') ? 'copied' : 'failed';
    echo get_headers('https://example.com/') === false ? 'none' : 'some'; // expect: blocking-call
    echo dns_get_record('example.com') === false ? 'none' : 'some'; // expect: blocking-call
    echo mail('ops@example.com', 'Alert', 'Disk full') ? 'sent' : 'failed'; // expect: blocking-call
}
