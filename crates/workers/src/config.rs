use std::thread::available_parallelism;

use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};

pub static IMGPROXY_REQUESTS_QUEUE_SIZE: env::Int = env::int("IMGPROXY_REQUESTS_QUEUE_SIZE");
pub static IMGPROXY_WORKERS: env::Int = env::int("IMGPROXY_WORKERS");
pub static AWS_LAMBDA_FUNCTION_NAME: env::String = env::string("AWS_LAMBDA_FUNCTION_NAME");

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// Maximum number of waiting requests; 0 means no limit.
    pub requests_queue_size: i64,
    pub workers_number: i64,
}

impl Default for Config {
    fn default() -> Self {
        let cpus = available_parallelism().map_or(1, |n| n.get() as i64);

        Self {
            requests_queue_size: 0,
            workers_number: cpus * 2,
        }
    }
}

impl Config {
    pub fn load_from_env(env: &Env) -> Result<Self> {
        let mut c = Self::default();

        // AWS Lambda: no queue and a single worker, whatever the other variables say.
        if AWS_LAMBDA_FUNCTION_NAME.get_env(env).is_some() {
            c.workers_number = 1;
            c.requests_queue_size = 0;

            tracing::info!("AWS Lambda environment detected, setting workers to 1");

            return Ok(c);
        }

        env::join([
            IMGPROXY_REQUESTS_QUEUE_SIZE.parse(env, &mut c.requests_queue_size),
            IMGPROXY_WORKERS.parse(env, &mut c.workers_number),
        ])?;

        Ok(c)
    }

    pub fn validate(&self) -> Result<()> {
        if self.requests_queue_size < 0 {
            return Err(IMGPROXY_REQUESTS_QUEUE_SIZE.error_negative());
        }

        if self.workers_number <= 0 {
            return Err(IMGPROXY_WORKERS.error_zero_or_negative());
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_from_env() {
        let mut env = Env::from_pairs([
            ("IMGPROXY_REQUESTS_QUEUE_SIZE", "5"),
            ("IMGPROXY_WORKERS", "3"),
        ]);
        assert_eq!(
            Config::load_from_env(&env).unwrap(),
            Config {
                requests_queue_size: 5,
                workers_number: 3
            }
        );

        env.insert("AWS_LAMBDA_FUNCTION_NAME", "fn");
        assert_eq!(
            Config::load_from_env(&env).unwrap(),
            Config {
                requests_queue_size: 0,
                workers_number: 1
            }
        );
    }
}
