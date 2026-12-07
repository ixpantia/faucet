# plumber2 example
#
# plumber2 does not pass query parameters as named function arguments.
# Instead they are available through the `query` argument.

#* Echo the parameter that was sent in
#*
#* @get /echo
#*
#* @query msg:string The message to echo back.
function(query) {
  msg <- if (is.null(query$msg)) "" else query$msg
  list(msg = paste0("The message is: '", msg, "'"))
}

#* Sleep for a number of seconds
#*
#* @get /sleep
#*
#* @query n:number Seconds to sleep
function(query) {
  n <- if (is.null(query$n)) 1L else as.numeric(query$n)
  Sys.sleep(n)
  list(ok = TRUE)
}
