fn main() {
  let mut e = elle::eval::Engine::new();
  println!("{:?}", e.run("t:([] sym:`a`b`a; px:10 20 30)"));
  println!("{:?}", e.run("select sum px by sym from t"));
}
