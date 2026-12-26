--TEST--
One million iterations across the boundary do not grow Zend memory or RSS
--SKIPIF--
<?php
if (getenv('USE_ZEND_ALLOC') === '0') {
    die('skip too slow under valgrind, and memory_get_usage() needs Zend MM');
}
?>
--FILE--
<?php
declare(strict_types=1);

// Rust allocates outside the Zend memory manager, so memory_get_usage()
// alone cannot see a Rust leak: the process RSS is checked as well.
function rss(): int
{
    $pages = (int) explode(' ', file_get_contents('/proc/self/statm'))[1];

    return $pages * 4096;
}

function work(int $i): void
{
    ocean_probe_echo_string("value $i");
    ocean_probe_echo_int_list([$i, $i + 1, $i + 2]);
    ocean_probe_word_lengths(['laut', "kata$i"]);
    $greeting = ocean_probe_greet("n$i");
    $greeting->message;
    $greeting->shout();
    ocean_probe_describe($greeting->withName('m'));
    try {
        ocean_probe_parse_port("bad$i");
    } catch (Exception) {
    }
    try {
        ocean_probe_echo_int('x');
    } catch (TypeError) {
    }
}

// Warm up allocators and caches before taking the baseline.
for ($i = 0; $i < 10_000; $i++) {
    work($i);
}
gc_collect_cycles();
$zend = memory_get_usage();
$rss = rss();

for ($i = 0; $i < 1_000_000; $i++) {
    work($i);
}
gc_collect_cycles();

$zendGrowth = memory_get_usage() - $zend;
$rssGrowth = rss() - $rss;
var_dump($zendGrowth < 16 * 1024);
var_dump($rssGrowth < 1024 * 1024);
var_dump(ocean_probe_live_greetings());
if ($zendGrowth >= 16 * 1024 || $rssGrowth >= 1024 * 1024) {
    echo "zend +$zendGrowth B, rss +$rssGrowth B\n";
}
?>
--EXPECT--
bool(true)
bool(true)
int(0)
