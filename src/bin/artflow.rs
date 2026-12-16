fn main() {
  let registry = artflow::default_registry();
  if let Err(err) = artflow::run_cli(registry) {
    eprintln!("artflow error: {err}");
    std::process::exit(1);
  }
}
