UPDATE meta
   SET value = json_remove(value, '$.key')
 WHERE key = 'sharing_config' AND json_valid(value);
