--TEST--
Vec<T> maps to a list, Vec<(K, V)> to an ordered associative array
--FILE--
<?php
declare(strict_types=1);

var_dump(ocean_probe_echo_int_list([]));
var_dump(ocean_probe_echo_int_list([1, 2, 3]) === [1, 2, 3]);

// Vec<T> keeps values only: keys are dropped and the result is a list.
var_dump(ocean_probe_echo_int_list([5 => 1, 9 => 2]) === [1, 2]);
var_dump(ocean_probe_echo_int_list(['a' => 1, 'b' => 2]) === [1, 2]);

// Insertion order is kept; a repeated key keeps its first position.
var_dump(ocean_probe_word_lengths(['laut', 'kopi', 'é', 'laut']));
?>
--EXPECT--
array(0) {
}
bool(true)
bool(true)
bool(true)
array(3) {
  ["laut"]=>
  int(4)
  ["kopi"]=>
  int(4)
  ["é"]=>
  int(1)
}
