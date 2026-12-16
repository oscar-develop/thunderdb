//! Test data for Redis: 1,000,000 keys of every type with nested prefixes,
//! plus a few huge keys. Everything goes under `seed:`; nothing else is deleted.
//!
//! ```text
//! cargo run --release -p thunderdb-redis --example seed -- [url] [keys]
//! ```
//!
//! By default `redis://127.0.0.1:6390/15` (the Redis from `dev/compose.yaml`, database 15, which the tests don't use) and 1,000,000 keys.

use std::time::Instant;

/// Each call creates the keys of one stretch inside the server: one round trip per 10,000.
const BATCH: &str = r#"
local areas = {'ventas','usuarios','pedidos','cache','colas','eventos','metricas','registros'}
local subs = {'es','ca','fr','pt','it','de','uk','us','mx','ar'}
for i = tonumber(ARGV[1]), tonumber(ARGV[2]) do
  local k = 'seed:' .. areas[i % 8 + 1] .. ':' .. subs[math.floor(i / 8) % 10 + 1] .. ':' .. (i % 100) .. ':' .. i
  local t = i % 16
  if t == 1 then redis.call('HSET', k, 'nombre', 'usuario ' .. i, 'edad', i % 90, 'activo', 'sí')
  elseif t == 2 then redis.call('RPUSH', k, 'uno', 'dos', i)
  elseif t == 3 then redis.call('SADD', k, 'rojo', 'verde', i)
  elseif t == 4 then redis.call('ZADD', k, i, 'a', i * 2, 'b')
  elseif t == 5 then redis.call('XADD', k, '*', 'evento', 'alta', 'id', i)
  elseif t == 6 then redis.call('SET', k, i, 'EX', 3600 + i % 86400)
  elseif t == 7 then redis.call('SET', k, '{"id":' .. i .. ',"nombre":"cliente ' .. i .. '","tags":["a","b"],"precio":12.5}')
  elseif t == 8 then redis.call('SET', k, string.char(0, 159, 146, 150, i % 256))
  else redis.call('SET', k, 'valor ' .. i) end
end
return 0
"#;

/// Big keys to test the detail's pages.
const BIG: &str = r#"
local n = tonumber(ARGV[1])
for i = 1, n do
  redis.call('HSET', 'seed:grande:hash', 'campo:' .. i, i)
  redis.call('ZADD', 'seed:grande:zset', i, 'miembro:' .. i)
  redis.call('SADD', 'seed:grande:set', 'elemento:' .. i)
end
for i = 1, n * 2, 1000 do
  local values = {}
  for j = i, i + 999 do values[#values + 1] = 'elemento ' .. j end
  redis.call('RPUSH', 'seed:grande:lista', unpack(values))
end
for i = 1, n / 2 do redis.call('XADD', 'seed:grande:stream', '*', 'n', i) end
redis.call('SET', 'seed:grande:texto', string.rep('Texto largo de prueba. ', 50000))
return 0
"#;

fn eval(script: &str) -> redis::Cmd {
    let mut cmd = redis::cmd("EVAL");
    cmd.arg(script).arg(0);
    cmd
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let url = args
        .next()
        .unwrap_or_else(|| "redis://127.0.0.1:6390/15".to_owned());
    let total: u64 = args.next().map_or(Ok(1_000_000), |n| n.parse())?;
    let client = redis::Client::open(url.as_str())?;
    let mut conn = client.get_multiplexed_async_connection().await?;
    let start = Instant::now();
    let mut from = 0;
    while from < total {
        let to = (from + 10_000).min(total) - 1;
        let _: i64 = eval(BATCH).arg(from).arg(to).query_async(&mut conn).await?;
        from = to + 1;
        if from % 100_000 == 0 {
            println!("{from} keys");
        }
    }
    let _: i64 = eval(BIG).arg(100_000).query_async(&mut conn).await?;
    println!(
        "{total} keys and 6 big ones in {:.1} s",
        start.elapsed().as_secs_f64()
    );
    Ok(())
}
