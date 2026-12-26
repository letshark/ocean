--TEST--
Extension is loaded on PHP 8.5.12+ NTS
--FILE--
<?php
declare(strict_types=1);

var_dump(extension_loaded('ocean'));
var_dump(version_compare(PHP_VERSION, '8.5.12', '>='));
var_dump(PHP_ZTS);
?>
--EXPECT--
bool(true)
bool(true)
bool(false)
